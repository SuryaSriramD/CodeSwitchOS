//! Bounded full-snapshot origin accounting. This is a compatibility prerequisite,
//! not paged production history, a native association proof or an activation.
use super::*;
use hmac::{Hmac, Mac};
use std::time::Instant;
const ROWS: usize = 4096;
const BYTES: usize = 32 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub enum ArchiveDomainAccountingBlocker {
    OriginalDomainAssociationUnavailable {
        project_id: Uuid,
        kind: ArchiveDomainKind,
        domain_id: Uuid,
    },
    ExistingDomainNeedsOrigin {
        project_id: Uuid,
        kind: ArchiveDomainKind,
        domain_id: Uuid,
    },
    FrozenDomainNeedsPublication {
        source_revision: u64,
        item_ordinal: u64,
    },
    FrozenDomainOwnershipUnknown {
        source_revision: u64,
        item_ordinal: u64,
    },
    AuxiliaryCommandAccountingRequired {
        project_id: Uuid,
        kind: ArchiveDomainKind,
        domain_id: Uuid,
    },
    UnpublishedAppendBlobIntent {
        project_id: Uuid,
        request_id: Uuid,
    },
    UnpublishedMutationBlobIntent {
        project_id: Uuid,
        request_id: Uuid,
        publication_id: Uuid,
    },
    ProjectLifecycleUnavailable {
        project_id: Uuid,
    },
    UnsupportedArchiveRecord {
        key_digest: String,
    },
    UnprovenOriginal {
        command_digest: String,
    },
}
/// One authenticated original domain version; native DTO validation must cover
/// the complete ordered slice, not only its final body.
pub struct ArchiveDomainAccountingVersion {
    record: ArchiveDomainRecord,
    body: Vec<u8>,
    originating_request_id: Option<Uuid>,
}
impl ArchiveDomainAccountingVersion {
    pub fn record(&self) -> &ArchiveDomainRecord {
        &self.record
    }
    pub fn canonical_body(&self) -> &[u8] {
        &self.body
    }
    pub fn originating_request_id(&self) -> Option<Uuid> {
        self.originating_request_id
    }
}
/// Private content returned only to a native original-owner/DTO validator.
/// There is no deserializer, constructor or inference/cleanup capability.
pub struct ArchiveDomainAccountingRecord {
    pub(super) record: ArchiveDomainRecord,
    pub(super) body: Vec<u8>,
    pub(super) original: Option<ProtectedRequestRecord>,
    pub(super) first_command: String,
    pub(super) origin_present: bool,
    pub(super) first_record: ArchiveDomainRecord,
    pub(super) first_body: Vec<u8>,
    pub(super) first_publication: Uuid,
    pub(super) first_parent_is_request: bool,
    pub(super) first_publication_digest: String,
    pub(super) first_domain_digest: String,
    pub(super) current_command: String,
    pub(super) current_revision: u64,
    pub(super) current_publication: Uuid,
    pub(super) current_parent_is_request: bool,
    pub(super) current_publication_digest: String,
    pub(super) current_domain_digest: String,
    versions: Vec<ArchiveDomainAccountingVersion>,
}
impl ArchiveDomainAccountingRecord {
    pub fn versions(&self) -> &[ArchiveDomainAccountingVersion] {
        &self.versions
    }
    pub fn record(&self) -> &ArchiveDomainRecord {
        &self.record
    }
    pub fn canonical_body(&self) -> &[u8] {
        &self.body
    }
    pub fn first_record(&self) -> &ArchiveDomainRecord {
        &self.first_record
    }
    pub fn canonical_first_body(&self) -> &[u8] {
        &self.first_body
    }
    pub fn original(&self) -> Option<&ProtectedRequestRecord> {
        self.original.as_ref()
    }
    pub fn original_domain_command(&self) -> &str {
        &self.first_command
    }
    pub fn has_origin(&self) -> bool {
        self.origin_present
    }
    fn binding(&self) -> Value {
        serde_json::json!([
            self.record,
            hex::encode(Sha256::digest(&self.body)),
            self.original,
            self.first_command,
            self.origin_present,
            self.first_record,
            hex::encode(Sha256::digest(&self.first_body)),
            self.first_publication,
            self.first_parent_is_request,
            self.first_publication_digest,
            self.first_domain_digest,
            self.current_command,
            self.current_revision,
            self.current_publication,
            self.current_parent_is_request,
            self.current_publication_digest,
            self.current_domain_digest,
            self.versions
                .iter()
                .map(|version| serde_json::json!([
                    version.record,
                    hex::encode(Sha256::digest(&version.body)),
                    version.originating_request_id
                ]))
                .collect::<Vec<_>>()
        ])
    }
}
/// Exact original instance and source capture. Zero blockers means storage
/// accounting only; every native association still requires the actual Core,
/// retained run/copy owners and lifecycle guard in the consuming coordinator.
pub struct ArchiveDomainOriginCensus {
    pub(super) instance: Uuid,
    pub(super) epoch: Uuid,
    pub(super) manifest_digest: String,
    pub(super) digest: String,
    blockers: Vec<ArchiveDomainAccountingBlocker>,
    pub(super) records: Vec<ArchiveDomainAccountingRecord>,
    pub(super) seal: Vec<u8>,
}
impl ArchiveDomainOriginCensus {
    pub fn epoch(&self) -> Uuid {
        self.epoch
    }
    pub fn manifest_digest(&self) -> &str {
        &self.manifest_digest
    }
    pub fn blockers(&self) -> &[ArchiveDomainAccountingBlocker] {
        &self.blockers
    }
    pub fn records(&self) -> &[ArchiveDomainAccountingRecord] {
        &self.records
    }
    pub(super) fn authenticate(&self, store: &Store) -> Result<()> {
        if self.instance != store.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        self.mac(&store.key)?
            .verify_slice(&self.seal)
            .map_err(|_| Error::IntegrityFailed)
    }
    pub(super) fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/ordinary-archive/domain-origin-census/v1\0");
        mac.update(&serde_json::to_vec(&(
            self.instance,
            self.epoch,
            &self.manifest_digest,
            &self.digest,
            &self.blockers,
        ))?);
        for record in &self.records {
            mac.update(&serde_json::to_vec(&record.binding())?);
        }
        Ok(mac)
    }
}
struct Budget {
    started: Instant,
    bytes: usize,
    digest: Sha256,
}
impl Budget {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            bytes: 0,
            digest: Sha256::new(),
        }
    }
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_add(bytes).ok_or(Error::InvalidInput)?;
        if self.bytes > BYTES || self.started.elapsed() > std::time::Duration::from_secs(5) {
            #[cfg(test)]
            eprintln!(
                "archive origin census budget refused: charged_bytes={}, maximum_bytes={}, elapsed_ms={}",
                self.bytes, BYTES, self.started.elapsed().as_millis()
            );
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
    fn bind(&mut self, value: &impl Serialize) -> Result<()> {
        let bytes = serde_json::to_vec(value)?;
        self.charge(bytes.len())?;
        self.digest.update((bytes.len() as u64).to_le_bytes());
        self.digest.update(bytes);
        Ok(())
    }
}
fn text(r: &rusqlite::Row<'_>, n: usize, limit: usize) -> rusqlite::Result<String> {
    let s = r.get_ref(n)?.as_str()?;
    if s.len() > limit {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(s.to_owned())
}
fn names(c: &Connection, budget: &mut Budget) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    // Unknown raw-UUID inventory/commit survivors cannot be classified away as
    // unrelated; original inventory is required before excluding a family.
    for sql in ["SELECT command_id FROM commands ORDER BY command_id LIMIT ?1","SELECT record_id FROM data_inventory_records WHERE record_kind='command' ORDER BY record_id LIMIT ?1","SELECT command_id FROM data_inventory_commits ORDER BY command_id LIMIT ?1","SELECT DISTINCT origin_command_id FROM data_inventory_records ORDER BY origin_command_id LIMIT ?1"]{
        let mut q=c.prepare(sql)?;let mut rows=q.query([ROWS as u64+1])?;
        while let Some(r)=rows.next()? {let name=text(r,0,256)?;budget.bind(&name)?;names.insert(name);if names.len()>ROWS{return Err(Error::InvalidInput);}}
    }
    Ok(names)
}
type RecordHistories = BTreeMap<String, BTreeMap<u64, (BoundRecord, Option<Uuid>)>>;
struct Parent {
    key: String,
    proof: AuthenticatedCommandProjection,
    digest: String,
    project: Uuid,
    request: Option<Uuid>,
}
fn parent(
    c: &Connection,
    key: &[u8; 32],
    name: &str,
    command: &str,
    proof: &AuthenticatedCommandProjection,
) -> Result<Option<(Uuid, Parent)>> {
    let (publication, project, request, digest) = if name
        .starts_with(&format!("{NAMESPACE}request."))
    {
        let value: ProtectedRequestRecord = serde_json::from_value(proof.projection.clone())?;
        value.validate()?;
        if name != value.identity.request_key()
            || metadata_in(c, key, value.identity.project_id, value.identity.request_id)?.as_ref()
                != Some(&value)
        {
            return Err(Error::IntegrityFailed);
        }
        let Some(digest) = value.publication_digest else {
            return Ok(None);
        };
        (
            value.identity.request_id,
            value.identity.project_id,
            Some(value.identity.request_id),
            digest,
        )
    } else if name.starts_with(&format!("{NAMESPACE}publication.")) {
        let value: UpdateRecord = serde_json::from_value(proof.projection.clone())?;
        if name != publication_key(value.publication_id)
            || command != name
            || value.format != INDEXED_RECORD_FORMAT
            || !hash(&value.binding_digest)
            || !hash(&value.inputs_digest)
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(native) = &value.native_settlement {
            native.validate(&value)?;
        }
        let original = metadata_in(c, key, value.project_id, value.originating_request_id)?
            .ok_or(Error::IntegrityFailed)?;
        validate_update_origin(c, key, &original)?;
        (
            value.publication_id,
            value.project_id,
            Some(value.originating_request_id),
            value.binding_digest,
        )
    } else if name.starts_with(&format!("{NAMESPACE}metadata.")) {
        let value: project_metadata::ProjectMetadataRecord =
            serde_json::from_value(proof.projection.clone())?;
        if name != project_metadata::key(value.publication_id)
            || command != name
            || value.format != INDEXED_RECORD_FORMAT
            || !hash(&value.binding_digest)
            || !hash(&value.inputs_digest)
        {
            return Err(Error::IntegrityFailed);
        }
        (
            value.publication_id,
            value.project_id,
            None,
            value.binding_digest,
        )
    } else if name == migration::bodies::KEY
        && proof
            .projection
            .get("bindingDigest")
            .is_some_and(|v| !v.is_null())
    {
        let id = Uuid::parse_str(command).map_err(|_| Error::IntegrityFailed)?;
        let project: Uuid = serde_json::from_value(
            proof
                .projection
                .get("projectId")
                .cloned()
                .ok_or(Error::IntegrityFailed)?,
        )?;
        let (original, request, digest) = migration::bodies::original_binding(c, key, id, project)?
            .ok_or(Error::IntegrityFailed)?;
        if original.projection != proof.projection
            || original.result != proof.result
            || original.ownership != proof.ownership
        {
            return Err(Error::IntegrityFailed);
        }
        return Ok(Some((
            id,
            Parent {
                key: name.to_owned(),
                proof: original,
                digest,
                project,
                request,
            },
        )));
    } else {
        return Ok(None);
    };
    if proof.ownership != protected(project).ownership {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some((
        publication,
        Parent {
            key: name.to_owned(),
            proof: proof.clone(),
            digest,
            project,
            request,
        },
    )))
}
fn body_reference(record: &BoundRecord) -> Result<Option<BlobRef>> {
    let Some(value) = record.projection.get("body") else {
        return Ok(None);
    };
    let body: BlobRef = serde_json::from_value(value.clone())?;
    crate::ordinary_archive::body(&body)?;
    Ok(Some(body))
}
fn domain(record: &BoundRecord) -> Result<Option<ArchiveDomainRecord>> {
    if !["handoff.", "settlement.", "policy.", "proposal."]
        .iter()
        .any(|prefix| record.key.starts_with(&format!("{NAMESPACE}{prefix}")))
    {
        return Ok(None);
    }
    let domain: ArchiveDomainRecord = serde_json::from_value(record.projection.clone())?;
    domain.validate()?;
    if domain.key() != record.key {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some(domain))
}
/// Discovery heads are protected metadata; project bodies and active records
/// remain project content. Derive the exception from the exact typed key and
/// value, never from the attribution claimed by the binding itself.
fn child_ownership(record: &BoundRecord, project: Uuid) -> Result<InventoryOwnership> {
    let revision = record
        .expected_revision
        .checked_add(1)
        .ok_or(Error::IntegrityFailed)?;
    if record.key == index::catalog_key(project) {
        let head: index::CatalogHead = serde_json::from_value(record.projection.clone())?;
        if head.format != INDEXED_RECORD_FORMAT
            || head.project_id != project
            || head.generation != revision
            || head.conversation_count > i64::MAX as u64
            || record.attribution != protected(project)
        {
            return Err(Error::IntegrityFailed);
        }
        return Ok(protected(project).ownership);
    }
    if record.key == index::active_key(project) {
        let head: index::ActiveHead = serde_json::from_value(record.projection.clone())?;
        if head.format != INDEXED_RECORD_FORMAT
            || head.project_id != project
            || head.generation != revision
            || head.active_count > i64::MAX as u64
            || record.attribution != protected(project)
        {
            return Err(Error::IntegrityFailed);
        }
        return Ok(protected(project).ownership);
    }
    Ok(InventoryOwnership::project(project.to_string()))
}
pub(super) fn capture(
    c: &Connection,
    key: &[u8; 32],
    instance: Uuid,
    blobs: &BlobStore,
) -> Result<ArchiveDomainOriginCensus> {
    let mut budget = Budget::new();
    let frozen = migration::domain_accounting_sources::capture(c, key, &mut |n| budget.charge(n))?;
    budget.bind(&frozen)?;
    let controls = migration::bodies::capture_blocker_controls(c, key, &frozen.freeze, &mut |n| {
        budget.charge(n)
    });
    #[cfg(test)]
    if let Err(error) = &controls {
        eprintln!(
            "archive origin census blocker-control capture refused: {error}; charged_bytes={}, elapsed_ms={}",
            budget.bytes, budget.started.elapsed().as_millis()
        );
    }
    let (blocker_controls, blocker_control_digest) = controls?;
    budget.bind(&blocker_control_digest)?;
    let (claim_root, identities) =
        request_claims::domain_census::occupied_domain_identities(c, key, &mut |n| {
            budget.charge(n)
        })?;
    budget.bind(&claim_root)?;
    // Preserve the existing ordinary-only census commitment bytes. Format2
    // adds a separate tagged reviewer commitment only when that domain exists.
    budget.bind(&identities.ordinary)?;
    if !identities.reviewer.is_empty() {
        budget.bind(&("reviewer-request-identities-v2", &identities.reviewer))?;
    }
    let mut originals = BTreeMap::new();
    // Only ordinary identities have ordinary request metadata.
    for identity in identities.ordinary {
        let value = metadata_in(c, key, identity.project_id, identity.request_id)?
            .ok_or(Error::IntegrityFailed)?;
        if value.identity != identity {
            return Err(Error::IntegrityFailed);
        }
        budget.bind(&value)?;
        originals.insert(identity.request_id, value);
    }
    let mut blockers = vec![];
    let mut parents = BTreeMap::new();
    let mut children = BTreeMap::new();
    let mut request_commands = BTreeSet::new();
    let mut fixed_keys = BTreeSet::new();
    let mut blob_intents = BTreeMap::new();
    let mut expected_blob_events = BTreeSet::new();
    let mut completed_blob_intents = BTreeSet::new();
    let mut mutation_intents = BTreeMap::new();
    let mut expected_mutation_events = BTreeSet::new();
    let mut completed_mutation_intents = BTreeSet::new();
    for command in names(c, &mut budget)? {
        let name: Option<String> = c
            .query_row(
                "SELECT projection_key FROM commands WHERE command_id=?1",
                [&command],
                |r| text(r, 0, 256),
            )
            .optional()?;
        let Some(name) = name else {
            return Err(Error::IntegrityFailed);
        };
        if frozen.receipts.iter().any(|r| r.command_id == command) {
            continue;
        }
        let raw_bytes: usize = c.query_row(
            "SELECT length(CAST(projection_json AS BLOB)) FROM commands WHERE command_id=?1",
            [&command],
            |r| r.get(0),
        )?;
        budget.charge(raw_bytes)?;
        let proof = match inventory::authenticated_command_projection_bounded_in(
            c,
            &name,
            &command,
            MAX_COMMIT_BYTES,
        ) {
            Ok(Some(proof)) => proof,
            Ok(None) => return Err(Error::IntegrityFailed),
            Err(_) => {
                // A current key name is not source exclusion evidence. Only
                // the exact storage-attested original and complete write set
                // can exclude an otherwise uninventoried, unrelated commit.
                match crate::commit_engine::execution_receipts::authenticated_archive_exclusion(
                    c,
                    key,
                    &command,
                    &mut |bytes| budget.charge(bytes),
                ) {
                    Ok(Some(binding)) => {
                        budget.bind(&serde_json::json!([command, binding]))?;
                        continue;
                    }
                    Err(Error::InvalidInput) => return Err(Error::InvalidInput),
                    Ok(None) | Err(_) => {}
                }
                budget.charge(0)?;
                blockers.push(ArchiveDomainAccountingBlocker::UnprovenOriginal {
                    command_digest: hex::encode(Sha256::digest(command.as_bytes())),
                });
                continue;
            }
        };
        budget.bind(&serde_json::json!([
            command,
            name,
            proof.projection,
            proof.result,
            proof.ownership
        ]))?;
        if blob_intent::family(&name) {
            let (record, result) =
                blob_intent::read_in(c, key, &name, &command)?.ok_or(Error::IntegrityFailed)?;
            if record.epoch != frozen.freeze.manifest.epoch
                || !expected_blob_events
                    .insert(result.first_sequence.ok_or(Error::IntegrityFailed)?)
                || blob_intents.insert(name.clone(), record).is_some()
            {
                return Err(Error::IntegrityFailed);
            }
        }
        if mutation_blob_intent::family(&name) {
            let (record, result) = mutation_blob_intent::read_in(c, key, &name, &command)?
                .ok_or(Error::IntegrityFailed)?;
            if record.epoch != frozen.freeze.manifest.epoch
                || !expected_mutation_events
                    .insert(result.first_sequence.ok_or(Error::IntegrityFailed)?)
                || mutation_intents.insert(name.clone(), record).is_some()
            {
                return Err(Error::IntegrityFailed);
            }
        }
        if name.starts_with(&format!("{NAMESPACE}request.")) {
            let record: ProtectedRequestRecord = serde_json::from_value(proof.projection.clone())?;
            if originals.get(&record.identity.request_id) != Some(&record) {
                return Err(Error::IntegrityFailed);
            }
            request_commands.insert(record.identity.request_id);
        }
        if parent(c, key, &name, &command, &proof)?
            .is_some_and(|(id, parent)| parents.insert(id, parent).is_some())
        {
            return Err(Error::IntegrityFailed);
        }
        if command.starts_with("ordinary-record:")
            && children
                .insert(command.clone(), (name.clone(), proof))
                .is_some()
        {
            return Err(Error::IntegrityFailed);
        }
        if name.starts_with(&format!("{NAMESPACE}domain-origin."))
            || name.starts_with(&format!("{NAMESPACE}domain-source."))
            || auxiliary::fixed_family(&name)
        {
            fixed_keys.insert(name);
        }
    }
    if request_commands != originals.keys().copied().collect() {
        return Err(Error::IntegrityFailed);
    }
    let parent_keys: BTreeSet<String> = parents.values().map(|parent| parent.key.clone()).collect();
    let mut expected_children = BTreeSet::new();
    let mut expected_events = BTreeSet::new();
    let mut by_key = RecordHistories::new();
    let mut historical_domains = vec![];
    let mut child_parents = BTreeMap::new();
    for (id, parent) in parents {
        let first = parent
            .proof
            .result
            .first_sequence
            .ok_or(Error::IntegrityFailed)?;
        if first == 0
            || parent
                .proof
                .result
                .last_sequence
                .is_none_or(|last| last < first || last > first.saturating_add(1))
        {
            return Err(Error::IntegrityFailed);
        }
        let (project, kind, payload, schema): (String, String, String, u32) = c
            .query_row(
                "SELECT project_id,kind,payload_json,schema_version FROM events WHERE sequence=?1",
                [first],
                |r| {
                    Ok((
                        text(r, 0, 256)?,
                        text(r, 1, 256)?,
                        text(r, 2, METADATA_BYTES)?,
                        r.get(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or(Error::IntegrityFailed)?;
        budget.charge(payload.len())?;
        let binding: PublicationBinding = serde_json::from_str(&payload)?;
        if schema != 1
            || project != parent.project.to_string()
            || kind != BINDING_EVENT
            || binding.publication_id != id
            || binding.project_id != parent.project
            || binding.originating_request_id != parent.request
            || binding.format != INDEXED_RECORD_FORMAT
            || binding.records.is_empty()
            || binding.records.len() > MAX_PUBLICATION_RECORDS
            || binding_digest(&binding)? != parent.digest
        {
            return Err(Error::IntegrityFailed);
        }
        if inventory::retained_attribution_in(c, InventoryRecordKind::Event, &first.to_string())?
            .ownership
            != InventoryOwnership::project(project)
        {
            return Err(Error::IntegrityFailed);
        }
        expected_events.insert(first);
        let intent_key = blob_intent::key(parent.project, id);
        if let Some(intent) = blob_intents.get(&intent_key) {
            let original = originals.get(&id).ok_or(Error::IntegrityFailed)?;
            if !parent.key.starts_with(&format!("{NAMESPACE}request."))
                || !blob_intent::matches_publication(intent, original, &binding)?
                || !completed_blob_intents.insert(intent_key)
            {
                return Err(Error::IntegrityFailed);
            }
        }
        let mutation_key = mutation_blob_intent::key(parent.project, id);
        if let Some(intent) = mutation_intents.get(&mutation_key) {
            let original = originals
                .get(&intent.original.identity.request_id)
                .ok_or(Error::IntegrityFailed)?;
            if parent.key != publication_key(id) {
                return Err(Error::IntegrityFailed);
            }
            let update: UpdateRecord = serde_json::from_value(parent.proof.projection.clone())?;
            if !mutation_blob_intent::matches_publication(intent, original, &update, &binding)?
                || !completed_mutation_intents.insert(mutation_key)
            {
                return Err(Error::IntegrityFailed);
            }
        }
        for (ordinal, record) in binding.records.into_iter().enumerate() {
            let (name, proof) = children
                .get(&record.command_id)
                .ok_or(Error::IntegrityFailed)?;
            if record.command_id != format!("ordinary-record:{id}:{ordinal}")
                || !expected_children.insert(record.command_id.clone())
                || name != &record.key
                || proof.result.revision
                    != record
                        .expected_revision
                        .checked_add(1)
                        .ok_or(Error::IntegrityFailed)?
                || proof.projection != record.projection
                || proof.ownership != record.attribution.ownership
                || record.attribution.ownership != child_ownership(&record, parent.project)?
                || proof.result.first_sequence.is_some()
                || proof.result.last_sequence.is_some()
                || inventory::retained_attribution_in(
                    c,
                    InventoryRecordKind::Command,
                    &record.command_id,
                )? != record.attribution
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(body) = body_reference(&record)? {
                budget.charge(usize::try_from(body.size).map_err(|_| Error::InvalidInput)?)?;
                blobs.get(&body)?;
            }
            if let Some(domain) = domain(&record)? {
                historical_domains.push(domain);
            }
            child_parents.insert(
                record.command_id.clone(),
                (
                    id,
                    parent.digest.clone(),
                    parent.key.starts_with(&format!("{NAMESPACE}request.")),
                ),
            );
            if by_key
                .entry(record.key.clone())
                .or_default()
                .insert(proof.result.revision, (record, parent.request))
                .is_some()
            {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    if expected_children != children.keys().cloned().collect() {
        return Err(Error::IntegrityFailed);
    }
    // Fixed-kind discovery also catches an event-only survivor after its
    // original command/inventory disappeared. It can never become empty input.
    let mut blob_query = c.prepare("SELECT sequence FROM events INDEXED BY events_kind_sequence WHERE kind=?1 ORDER BY sequence LIMIT ?2")?;
    let blob_events = blob_query
        .query_map(params![blob_intent::EVENT, ROWS as u64 + 1], |row| {
            row.get::<_, u64>(0)
        })?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    if blob_events.len() > ROWS {
        return Err(Error::InvalidInput);
    }
    budget.bind(&blob_events)?;
    if blob_events != expected_blob_events {
        return Err(Error::IntegrityFailed);
    }
    for (name, intent) in &blob_intents {
        if !completed_blob_intents.contains(name) {
            blockers.push(
                ArchiveDomainAccountingBlocker::UnpublishedAppendBlobIntent {
                    project_id: intent.identity.project_id,
                    request_id: intent.identity.request_id,
                },
            );
        }
    }
    let mut mutation_query = c.prepare("SELECT sequence FROM events INDEXED BY events_kind_sequence WHERE kind=?1 ORDER BY sequence LIMIT ?2")?;
    let mutation_events = mutation_query
        .query_map(
            params![mutation_blob_intent::EVENT, ROWS as u64 + 1],
            |row| row.get::<_, u64>(0),
        )?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    if mutation_events.len() > ROWS {
        return Err(Error::InvalidInput);
    }
    budget.bind(&mutation_events)?;
    if mutation_events != expected_mutation_events {
        return Err(Error::IntegrityFailed);
    }
    for (name, intent) in &mutation_intents {
        if !completed_mutation_intents.contains(name) {
            blockers.push(
                ArchiveDomainAccountingBlocker::UnpublishedMutationBlobIntent {
                    project_id: intent.original.identity.project_id,
                    request_id: intent.original.identity.request_id,
                    publication_id: intent.publication,
                },
            );
        }
    }
    let mut q=c.prepare("SELECT sequence FROM events INDEXED BY events_kind_sequence WHERE kind=?1 ORDER BY sequence LIMIT ?2")?;
    let events = q
        .query_map(params![BINDING_EVENT, ROWS as u64 + 1], |r| {
            r.get::<_, u64>(0)
        })?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    if events.len() > ROWS {
        return Err(Error::InvalidInput);
    }
    if events != expected_events {
        return Err(Error::IntegrityFailed);
    }
    let mut records = vec![];
    let mut accounted_fixed = BTreeSet::new();
    for (name, versions) in &by_key {
        if versions.keys().copied().ne(1..=versions.len() as u64) {
            return Err(Error::IntegrityFailed);
        }
        let (_, (last, _)) = versions.last_key_value().ok_or(Error::IntegrityFailed)?;
        let owner = &last.attribution.ownership;
        let head = bound_head_in(c, key, name, owner)?.ok_or(Error::IntegrityFailed)?;
        if head.command_id != last.command_id
            || head.projection != last.projection
            || head.result.revision != versions.len() as u64
        {
            return Err(Error::IntegrityFailed);
        }
        budget.bind(&serde_json::json!([
            name,
            head.command_id,
            head.projection,
            head.result,
            head.ownership
        ]))?;
        let Some(domain) = domain(last)? else {
            continue;
        };
        let body = blobs.get(&domain.body)?;
        budget.charge(body.len())?;
        let (first_bound, first_request) =
            &versions.first_key_value().ok_or(Error::IntegrityFailed)?.1;
        let first = &first_bound.command_id;
        let first_record = self::domain(first_bound)?.ok_or(Error::IntegrityFailed)?;
        budget.charge(usize::try_from(first_record.body.size).map_err(|_| Error::InvalidInput)?)?;
        let first_body = blobs.get(&first_record.body)?;
        // First publication, never the latest updater, supplies the original.
        // A historical domain parent has no request: resolve only a unique
        // occupied identity matching its exact authenticated frozen item.
        let original = if let Some(request) = first_request {
            originals.get(request).cloned()
        } else if let Some(source) = &first_record.legacy_source {
            let item = frozen
                .domains
                .iter()
                .find(|item| &item.locator == source && item.body == first_record.body);
            match item.map(|item| &item.kind) {
                Some(ArchiveMigrationItemKind::Domain {
                    project_id: Some(project),
                    parent_turn_id: Some(turn),
                    ..
                }) => {
                    let mut matching = originals.values().filter(|value| {
                        value.identity.project_id == *project && value.identity.turn_id == *turn
                    });
                    let first = matching.next().cloned();
                    if matching.next().is_some() {
                        None
                    } else {
                        first
                    }
                }
                _ => None,
            }
        } else {
            None
        };
        if original.is_none()
            && matches!(
                domain.kind,
                ArchiveDomainKind::SourceSettlement | ArchiveDomainKind::ParallelProposal
            )
        {
            blockers.push(
                ArchiveDomainAccountingBlocker::OriginalDomainAssociationUnavailable {
                    project_id: domain.project_id,
                    kind: domain.kind,
                    domain_id: domain.id,
                },
            );
        }
        let (first_publication, first_publication_digest, first_parent_is_request) =
            child_parents.get(first).ok_or(Error::IntegrityFailed)?;
        let mut origin_present = false;
        if matches!(
            domain.kind,
            ArchiveDomainKind::SourceSettlement | ArchiveDomainKind::ParallelProposal
        ) {
            let origin_name = origin_key(domain.project_id, domain.kind, domain.id);
            let source_name = source_key(domain.project_id, domain.kind, domain.id);
            let origin = fixed_current(c, &origin_name, &protected(domain.project_id).ownership)?;
            if let Some(origin) = origin {
                let value: DomainOriginRecord = serde_json::from_value(origin.projection)?;
                value.validate()?;
                let source = fixed_current(
                    c,
                    &source_name,
                    &InventoryOwnership::project(domain.project_id.to_string()),
                )?
                .ok_or(Error::IntegrityFailed)?;
                let source: DomainOriginSource = serde_json::from_value(source.projection)?;
                let locator = if domain.kind == ArchiveDomainKind::SourceSettlement {
                    ArchiveRequestDomain::SourceSettlement
                } else {
                    let prefix = format!("{}:", value.identity.turn_id);
                    ArchiveRequestDomain::ParallelProposal {
                        native_request_id: source
                            .original_key
                            .strip_prefix(&prefix)
                            .ok_or(Error::IntegrityFailed)?
                            .to_owned(),
                    }
                };
                if value.first_domain_command != *first
                    || !matches!(
                        read_in(c, key, &value.identity, &locator)?,
                        DomainOriginRead::Present { .. }
                    )
                {
                    return Err(Error::IntegrityFailed);
                }
                accounted_fixed.insert(origin_name);
                accounted_fixed.insert(source_name);
                origin_present = true;
            } else {
                blockers.push(ArchiveDomainAccountingBlocker::ExistingDomainNeedsOrigin {
                    project_id: domain.project_id,
                    kind: domain.kind,
                    domain_id: domain.id,
                });
            }
        }
        let (current_publication, current_publication_digest, current_parent_is_request) =
            child_parents
                .get(&last.command_id)
                .ok_or(Error::IntegrityFailed)?;
        let mut domain_versions = vec![];
        for (bound, request) in versions.values() {
            let record = self::domain(bound)?.ok_or(Error::IntegrityFailed)?;
            budget.charge(usize::try_from(record.body.size).map_err(|_| Error::InvalidInput)?)?;
            let body = blobs.get(&record.body)?;
            domain_versions.push(ArchiveDomainAccountingVersion {
                record,
                body,
                originating_request_id: *request,
            });
        }
        records.push(ArchiveDomainAccountingRecord {
            record: domain,
            body,
            original,
            first_command: first.clone(),
            origin_present,
            first_record,
            first_body,
            first_publication: *first_publication,
            first_parent_is_request: *first_parent_is_request,
            first_publication_digest: first_publication_digest.clone(),
            first_domain_digest: domain_digest(&first_bound.projection)?,
            current_command: last.command_id.clone(),
            current_revision: versions.len() as u64,
            current_publication: *current_publication,
            current_parent_is_request: *current_parent_is_request,
            current_publication_digest: current_publication_digest.clone(),
            current_domain_digest: domain_digest(&last.projection)?,
            versions: domain_versions,
        });
    }
    auxiliary::account(
        c,
        key,
        frozen.freeze.manifest.epoch,
        &frozen.freeze.manifest.digest()?,
        &mut records,
        &originals.keys().copied().collect(),
        &mut accounted_fixed,
    )?;
    for entry in &records {
        if matches!(
            entry.record.kind,
            ArchiveDomainKind::Handoff | ArchiveDomainKind::FailoverPolicy
        ) && !entry.origin_present
        {
            blockers.push(
                ArchiveDomainAccountingBlocker::AuxiliaryCommandAccountingRequired {
                    project_id: entry.record.project_id,
                    kind: entry.record.kind,
                    domain_id: entry.record.id,
                },
            );
        }
    }
    if fixed_keys != accounted_fixed {
        return Err(Error::IntegrityFailed);
    }
    // Projection/inventory-only namespace survivors must have a retained child
    // or fixed original, even if all command bodies were removed together.
    let mut q=c.prepare("SELECT projection_key FROM projections WHERE projection_key>=?1 AND projection_key<?2 UNION SELECT record_id FROM data_inventory_records WHERE record_kind='projection' AND record_id>=?1 AND record_id<?2 ORDER BY 1 LIMIT ?3")?;
    let keys = q
        .query_map(
            params![NAMESPACE, "ordinary.archive.v1/", ROWS as u64 + 1],
            |r| text(r, 0, 256),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if keys.len() > ROWS {
        return Err(Error::InvalidInput);
    }
    let source_keys: BTreeSet<String> = frozen
        .receipts
        .iter()
        .map(|source| {
            format!(
                "{NAMESPACE}migration-source.{}.{}.{}",
                frozen.freeze.manifest.epoch,
                match source.namespace {
                    SourceNamespace::Journal => "journal",
                    SourceNamespace::OutboxStages => "outbox",
                },
                source.revision
            )
        })
        .collect();
    for name in keys {
        let raw_projection: Option<(u64, String)> = c
            .query_row(
                "SELECT revision,value_json FROM projections WHERE projection_key=?1",
                [&name],
                |r| Ok((r.get(0)?, text(r, 1, METADATA_BYTES)?)),
            )
            .optional()?;
        let raw_inventory:Option<(String,String,String)>=c.query_row("SELECT origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[&name],|r|Ok((text(r,0,256)?,text(r,1,64)?,text(r,2,4096)?))).optional()?;
        budget.bind(&serde_json::json!([name, raw_projection, raw_inventory]))?;
        if let Some(raw) = name.strip_prefix(&format!("{NAMESPACE}request.")) {
            let id = Uuid::parse_str(raw).map_err(|_| Error::IntegrityFailed)?;
            if id.to_string() != raw
                || originals
                    .get(&id)
                    .is_none_or(|original| original.identity.request_key() != name)
            {
                return Err(Error::IntegrityFailed);
            }
        }
        if (name.starts_with(&format!("{NAMESPACE}publication."))
            || name.starts_with(&format!("{NAMESPACE}metadata.")))
            && !parent_keys.contains(&name)
        {
            return Err(Error::IntegrityFailed);
        }
        let content = [
            "conversation.",
            "turn.",
            "active.",
            "catalog.",
            "active-index.",
            "handoff.",
            "settlement.",
            "policy.",
            "proposal.",
        ]
        .iter()
        .any(|prefix| name.starts_with(&format!("{NAMESPACE}{prefix}")));
        if content && !by_key.contains_key(&name) {
            return Err(Error::IntegrityFailed);
        }
        if (name.starts_with(&format!("{NAMESPACE}domain-origin."))
            || name.starts_with(&format!("{NAMESPACE}domain-source."))
            || auxiliary::fixed_family(&name))
            && !accounted_fixed.contains(&name)
        {
            return Err(Error::IntegrityFailed);
        }
        let classified = content
            || name.starts_with(&format!("{NAMESPACE}request."))
            || parent_keys.contains(&name)
            || accounted_fixed.contains(&name)
            || blob_intents.contains_key(&name)
            || mutation_intents.contains_key(&name);
        if !classified {
            let known_control = matches!(
                name.as_str(),
                "ordinary.archive.v1.migration-current"
                    | "ordinary.archive.v1.migration-identities"
                    | "ordinary.archive.v1.migration-bodies"
                    | "ordinary.archive.v1.activation"
            ) || source_keys.contains(&name)
                || blocker_controls.contains(&name);
            if known_control {
                let proof = inventory::authenticated_latest_projection_in(c, &name)?
                    .ok_or(Error::IntegrityFailed)?;
                budget.bind(&serde_json::json!([
                    name,
                    proof.command_id,
                    proof.projection,
                    proof.result,
                    proof.ownership
                ]))?;
            } else {
                // No unknown/new auxiliary family can silently certify itself
                // by sharing the archive prefix or publishing inventoried JSON.
                blockers.push(ArchiveDomainAccountingBlocker::UnsupportedArchiveRecord {
                    key_digest: hex::encode(Sha256::digest(name.as_bytes())),
                });
            }
        }
    }
    for item in &frozen.domains {
        let ArchiveMigrationItemKind::Domain {
            kind,
            project_id,
            record_id,
            ..
        } = &item.kind
        else {
            return Err(Error::IntegrityFailed);
        };
        let (Some(project), Some(id)) = (project_id, record_id) else {
            blockers.push(
                ArchiveDomainAccountingBlocker::FrozenDomainOwnershipUnknown {
                    source_revision: item.locator.source.revision,
                    item_ordinal: item.locator.item_ordinal,
                },
            );
            continue;
        };
        if !historical_domains.iter().any(|record| {
            record.kind == *kind
                && record.project_id == *project
                && record.id == *id
                && record.legacy_source.as_ref() == Some(&item.locator)
                && record.body == item.body
        }) {
            blockers.push(
                ArchiveDomainAccountingBlocker::FrozenDomainNeedsPublication {
                    source_revision: item.locator.source.revision,
                    item_ordinal: item.locator.item_ordinal,
                },
            );
        }
    }
    let projects: BTreeSet<Uuid> = originals
        .values()
        .map(|v| v.identity.project_id)
        .chain(records.iter().map(|r| r.record.project_id))
        .collect();
    for project in projects {
        let name = format!("project.lifecycle.v1.{project}");
        let proof = inventory::authenticated_latest_projection_in(c, &name)?;
        budget.bind(
            &proof
                .as_ref()
                .map(|p| serde_json::json!([p.command_id, p.projection, p.result, p.ownership])),
        )?;
        let guard = ProjectionGuard {
            key: name,
            expected_revision: proof.as_ref().map_or(0, |p| p.result.revision),
        };
        if request_claims::active_lifecycle(c, &guard).is_err() {
            blockers.push(
                ArchiveDomainAccountingBlocker::ProjectLifecycleUnavailable {
                    project_id: project,
                },
            );
        }
    }
    budget.bind(&blockers)?;
    for record in &records {
        budget.bind(&record.binding())?;
    }
    Ok(ArchiveDomainOriginCensus {
        instance,
        epoch: frozen.freeze.manifest.epoch,
        manifest_digest: frozen.freeze.manifest.digest()?,
        digest: hex::encode(budget.digest.finalize()),
        blockers,
        records,
        seal: vec![],
    })
}
impl Store {
    pub fn observe_archive_domain_origins(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
    ) -> Result<ArchiveDomainOriginCensus> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut observation = capture(&tx, &self.key, self.archive_instance, blobs)?;
        observation.seal = observation.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(observation)
    }
    pub fn validate_archive_domain_origins(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        observation: &ArchiveDomainOriginCensus,
    ) -> Result<()> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        if observation.instance != self.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        observation
            .mac(&self.key)?
            .verify_slice(&observation.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let now = capture(&tx, &self.key, self.archive_instance, blobs)?;
        if now.digest != observation.digest
            || now.epoch != observation.epoch
            || now.manifest_digest != observation.manifest_digest
        {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "ordinary_archive_domain_accounting_tests.rs"]
mod tests;
