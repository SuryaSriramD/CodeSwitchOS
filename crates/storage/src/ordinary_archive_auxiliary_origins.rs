//! Historical auxiliary command accounting. These witnesses preserve occupied
//! IDs; they never prove vacancy, create an ordinary request, or grant a native
//! handoff/policy operation. Live alias publication still needs its own root.
use super::*;
use accounting::{ArchiveDomainAccountingRecord, ArchiveDomainOriginCensus};
const AUX_FORMAT: u32 = 1;
const COMMANDS: usize = 128;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Action {
    Verify,
    Cancel,
    Create,
    Policy,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CommandFact {
    id: Uuid,
    action: Action,
    digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ParentWitness {
    publication: Uuid,
    command: String,
    revision: u64,
    binding_digest: String,
    child_digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AuxiliaryOrigin {
    format: u32,
    epoch: Uuid,
    manifest_digest: String,
    project: Uuid,
    kind: ArchiveDomainKind,
    domain: Uuid,
    first: ParentWitness,
    baseline: ParentWitness,
    history_digest: String,
    source_digest: String,
    commands: Vec<CommandFact>,
}
// Locators/record body references stay private project content. No full raw
// command payload or policy/checkpoint content enters protected occupancy.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AuxiliarySource {
    format: u32,
    records: Vec<ArchiveDomainRecord>,
}
fn supported(kind: ArchiveDomainKind) -> bool {
    matches!(
        kind,
        ArchiveDomainKind::Handoff | ArchiveDomainKind::FailoverPolicy
    )
}
fn origin_key(project: Uuid, kind: ArchiveDomainKind, domain: Uuid) -> String {
    format!("{NAMESPACE}aux-origin.{}.{project}.{domain}", kind.key())
}
fn source_key(project: Uuid, kind: ArchiveDomainKind, domain: Uuid) -> String {
    format!("{NAMESPACE}aux-source.{}.{project}.{domain}", kind.key())
}
pub(super) fn fixed_family(name: &str) -> bool {
    ["aux-origin.", "aux-source."]
        .iter()
        .any(|s| name.starts_with(&format!("{NAMESPACE}{s}")))
}
fn canonical_id(text: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(text).map_err(|_| Error::IntegrityFailed)?;
    if id.is_nil() || id.to_string() != text {
        return Err(Error::IntegrityFailed);
    }
    Ok(id)
}
fn required<'a>(value: &'a Value, name: &str) -> Result<&'a Value> {
    value.get(name).ok_or(Error::IntegrityFailed)
}
fn object<'a>(value: &'a Value, name: &str) -> Result<&'a serde_json::Map<String, Value>> {
    required(value, name)?
        .as_object()
        .ok_or(Error::IntegrityFailed)
}
fn commands(entry: &ArchiveDomainAccountingRecord) -> Result<Vec<CommandFact>> {
    let mut retained = BTreeMap::<Uuid, CommandFact>::new();
    let mut first = true;
    for version in entry.versions() {
        let body: Value = serde_json::from_slice(version.canonical_body())?;
        let mut current = BTreeMap::new();
        match entry.record().kind {
            ArchiveDomainKind::FailoverPolicy => {
                let receipts = object(&body, "receipts")?;
                let policy = required(&body, "policy")?;
                let revision = required(policy, "revision")?
                    .as_u64()
                    .ok_or(Error::IntegrityFailed)?;
                if receipts.len() > COMMANDS
                    || revision != receipts.len() as u64
                    || (first && revision > 1)
                    || receipts.len() > retained.len() + 1
                {
                    return Err(Error::IntegrityFailed);
                }
                let mut revisions = BTreeSet::new();
                for (id, receipt) in receipts {
                    let expected = required(receipt, "expectedRevision")?
                        .as_u64()
                        .ok_or(Error::IntegrityFailed)?;
                    let result = required(receipt, "result")?;
                    let next = required(result, "revision")?
                        .as_u64()
                        .ok_or(Error::IntegrityFailed)?;
                    if expected.checked_add(1) != Some(next)
                        || next > revision
                        || !revisions.insert(next)
                        || required(receipt, "enabled")? != required(result, "enabled")?
                        || required(result, "maxAutomaticAttempts")?.as_u64() != Some(1)
                        || (next == revision && result != policy)
                    {
                        return Err(Error::IntegrityFailed);
                    }
                    let id = canonical_id(id)?;
                    current.insert(
                        id,
                        CommandFact {
                            id,
                            action: Action::Policy,
                            digest: digest(
                                "CodeSwitchOS/ordinary-archive/aux-policy-command/v1",
                                receipt,
                            )?,
                        },
                    );
                }
                if required(policy, "maxAutomaticAttempts")?.as_u64() != Some(1) {
                    return Err(Error::IntegrityFailed);
                }
            }
            ArchiveDomainKind::Handoff => {
                let aliases = object(&body, "commands")?;
                // The frozen original preview is the command-set baseline. A
                // first observed body already containing commands is partial.
                if aliases.len() > COMMANDS
                    || (first && !aliases.is_empty())
                    || aliases.len() > retained.len() + 1
                {
                    return Err(Error::IntegrityFailed);
                }
                for (id, action) in aliases {
                    let action = match action.as_str() {
                        Some("verify") => Action::Verify,
                        Some("cancel") => Action::Cancel,
                        Some("create") => Action::Create,
                        _ => return Err(Error::IntegrityFailed),
                    };
                    let id = canonical_id(id)?;
                    let binding = serde_json::json!([
                        entry.record().project_id,
                        entry.record().id,
                        required(&body, "sourceId")?,
                        required(&body, "targetProvider")?,
                        required(&body, "digest")?,
                        action
                    ]);
                    current.insert(
                        id,
                        CommandFact {
                            id,
                            action,
                            digest: digest(
                                "CodeSwitchOS/ordinary-archive/aux-handoff-command/v1",
                                &binding,
                            )?,
                        },
                    );
                }
                let verification = required(&body, "verification")?;
                if let Some(id) = verification.get("commandId").filter(|v| !v.is_null()) {
                    let id = canonical_id(id.as_str().ok_or(Error::IntegrityFailed)?)?;
                    if current
                        .get(&id)
                        .is_none_or(|fact| fact.action != Action::Verify)
                    {
                        return Err(Error::IntegrityFailed);
                    }
                }
                let creates = current
                    .values()
                    .filter(|fact| fact.action == Action::Create)
                    .count();
                let activated = body.get("activatedConversation").filter(|v| !v.is_null());
                if creates > 1 || (creates == 1) != activated.is_some() {
                    return Err(Error::IntegrityFailed);
                }
                if let Some(id) = activated {
                    canonical_id(id.as_str().ok_or(Error::IntegrityFailed)?)?;
                }
            }
            _ => return Err(Error::InvalidInput),
        }
        for (id, fact) in &retained {
            if current.get(id) != Some(fact) {
                return Err(Error::IntegrityFailed);
            }
        }
        retained = current;
        first = false;
    }
    if first {
        return Err(Error::IntegrityFailed);
    }
    Ok(retained.into_values().collect())
}
fn source(entry: &ArchiveDomainAccountingRecord, manifest: &str) -> Result<AuxiliarySource> {
    let record = entry.record();
    if !supported(record.kind)
        || entry.first_parent_is_request
        || entry.current_parent_is_request
        || entry.original().is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    let expected = record.id.to_string();
    let mut records = vec![];
    for version in entry.versions() {
        let value = version.record();
        let locator = value.legacy_source.as_ref().ok_or(Error::IntegrityFailed)?;
        if version.originating_request_id().is_some()
            || value.kind != record.kind
            || value.project_id != record.project_id
            || value.id != record.id
            || locator.manifest_digest != manifest
            || locator.original_key != expected
        {
            return Err(Error::IntegrityFailed);
        }
        records.push(value.clone());
    }
    if records.first() != Some(entry.first_record()) || records.last() != Some(record) {
        return Err(Error::IntegrityFailed);
    }
    Ok(AuxiliarySource {
        format: AUX_FORMAT,
        records,
    })
}
fn expected(
    entry: &ArchiveDomainAccountingRecord,
    epoch: Uuid,
    manifest: &str,
) -> Result<(AuxiliaryOrigin, AuxiliarySource)> {
    let source = source(entry, manifest)?;
    let version_hashes = entry
        .versions()
        .iter()
        .map(|v| serde_json::json!([v.record(), hex::encode(Sha256::digest(v.canonical_body()))]))
        .collect::<Vec<_>>();
    let origin = AuxiliaryOrigin {
        format: AUX_FORMAT,
        epoch,
        manifest_digest: manifest.into(),
        project: entry.record().project_id,
        kind: entry.record().kind,
        domain: entry.record().id,
        first: ParentWitness {
            publication: entry.first_publication,
            command: entry.first_command.clone(),
            revision: 1,
            binding_digest: entry.first_publication_digest.clone(),
            child_digest: entry.first_domain_digest.clone(),
        },
        baseline: ParentWitness {
            publication: entry.current_publication,
            command: entry.current_command.clone(),
            revision: entry.current_revision,
            binding_digest: entry.current_publication_digest.clone(),
            child_digest: entry.current_domain_digest.clone(),
        },
        history_digest: digest(
            "CodeSwitchOS/ordinary-archive/aux-history/v1",
            &version_hashes,
        )?,
        source_digest: digest("CodeSwitchOS/ordinary-archive/aux-source/v1", &source)?,
        commands: commands(entry)?,
    };
    origin.validate()?;
    Ok((origin, source))
}
impl AuxiliaryOrigin {
    fn key(&self) -> String {
        origin_key(self.project, self.kind, self.domain)
    }
    fn source_key(&self) -> String {
        source_key(self.project, self.kind, self.domain)
    }
    fn validate(&self) -> Result<()> {
        if self.format != AUX_FORMAT
            || !supported(self.kind)
            || [self.epoch, self.project, self.domain]
                .iter()
                .any(Uuid::is_nil)
            || !hash(&self.manifest_digest)
            || !hash(&self.history_digest)
            || !hash(&self.source_digest)
            || self.commands.len() > COMMANDS
            || (self.kind == ArchiveDomainKind::FailoverPolicy && self.domain != self.project)
        {
            return Err(Error::IntegrityFailed);
        }
        let mut prior = None;
        for command in &self.commands {
            if command.id.is_nil()
                || !hash(&command.digest)
                || prior.is_some_and(|id| id >= command.id)
                || (command.action == Action::Policy)
                    != (self.kind == ArchiveDomainKind::FailoverPolicy)
            {
                return Err(Error::IntegrityFailed);
            }
            prior = Some(command.id);
        }
        if self.first.revision != 1
            || self.baseline.revision == 0
            || self.baseline.revision > i64::MAX as u64
        {
            return Err(Error::IntegrityFailed);
        }
        for parent in [&self.first, &self.baseline] {
            let ordinal = parent
                .command
                .strip_prefix(&format!("ordinary-record:{}:", parent.publication))
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or(Error::IntegrityFailed)?;
            if parent.publication.is_nil()
                || ordinal >= MAX_PUBLICATION_RECORDS
                || parent.command != format!("ordinary-record:{}:{ordinal}", parent.publication)
                || !hash(&parent.binding_digest)
                || !hash(&parent.child_digest)
            {
                return Err(Error::IntegrityFailed);
            }
        }
        Ok(())
    }
}
fn parents(c: &Connection, key: &[u8; 32], origin: &AuxiliaryOrigin) -> Result<()> {
    origin.validate()?;
    if request_claims::historical_root_epoch(c, key)? != Some(origin.epoch) {
        return Err(Error::IntegrityFailed);
    }
    for parent in [&origin.first, &origin.baseline] {
        let (proof, request, binding) =
            migration::bodies::original_binding(c, key, parent.publication, origin.project)?
                .ok_or(Error::IntegrityFailed)?;
        if request.is_some()
            || binding != parent.binding_digest
            || proof.ownership
                != (InventoryOwnership {
                    application: true,
                    projects: vec![],
                })
        {
            return Err(Error::IntegrityFailed);
        }
        let child = inventory::authenticated_command_projection_in(
            c,
            &domain_key(origin.project, origin.kind, origin.domain),
            &parent.command,
        )?
        .ok_or(Error::IntegrityFailed)?;
        if child.ownership != InventoryOwnership::project(origin.project.to_string())
            || child.result.revision != parent.revision
            || domain_digest(&child.projection)? != parent.child_digest
        {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(())
}
fn receipt(
    c: &Connection,
    key: &[u8; 32],
    origin: &AuxiliaryOrigin,
) -> Result<Option<CommitResult>> {
    parents(c, key, origin)?;
    let name = origin.key();
    let old = fixed_original(c, &name, &protected(origin.project).ownership)?;
    let Some(old) = old else {
        if inventory::authenticated_latest_projection_in(c, &name)?.is_some() {
            return Err(Error::IntegrityFailed);
        }
        return Ok(None);
    };
    let saved: AuxiliaryOrigin = serde_json::from_value(old.projection)?;
    saved.validate()?;
    if saved != *origin {
        return Err(Error::IdempotencyConflict);
    }
    Ok(Some(CommitResult {
        duplicate: true,
        ..old.result
    }))
}
/// Strict global collision check. No negative/vacant command result escapes.
/// Proposal child command IDs are reserved too, even before their request claim.
fn global_commands(
    records: &[ArchiveDomainAccountingRecord],
    ordinary: &BTreeSet<Uuid>,
) -> Result<()> {
    let mut ids = BTreeSet::new();
    for entry in records.iter().filter(|r| supported(r.record().kind)) {
        for command in commands(entry)? {
            if ordinary.contains(&command.id) || !ids.insert(command.id) {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    for entry in records
        .iter()
        .filter(|r| r.record().kind == ArchiveDomainKind::ParallelProposal)
    {
        for version in entry.versions() {
            let body: Value = serde_json::from_slice(version.canonical_body())?;
            for child in required(&body, "children")?
                .as_array()
                .ok_or(Error::IntegrityFailed)?
            {
                let id = canonical_id(
                    required(child, "command_id")?
                        .as_str()
                        .ok_or(Error::IntegrityFailed)?,
                )?;
                if ids.contains(&id) {
                    return Err(Error::IntegrityFailed);
                }
            }
        }
    }
    Ok(())
}
/// Called by the same full census after all domain children and originals have
/// been authenticated. Only exact known fixed witnesses enter its key closure.
pub(super) fn account(
    c: &Connection,
    key: &[u8; 32],
    epoch: Uuid,
    manifest: &str,
    records: &mut [ArchiveDomainAccountingRecord],
    ordinary: &BTreeSet<Uuid>,
    fixed: &mut BTreeSet<String>,
) -> Result<()> {
    global_commands(records, ordinary)?;
    for entry in records.iter_mut().filter(|r| supported(r.record().kind)) {
        let name = origin_key(
            entry.record().project_id,
            entry.record().kind,
            entry.record().id,
        );
        let source_name = source_key(
            entry.record().project_id,
            entry.record().kind,
            entry.record().id,
        );
        let original = fixed_current(c, &name, &protected(entry.record().project_id).ownership)?;
        let private = fixed_current(
            c,
            &source_name,
            &InventoryOwnership::project(entry.record().project_id.to_string()),
        )?;
        let Some(original) = original else {
            if private.is_some() {
                return Err(Error::IntegrityFailed);
            }
            continue;
        };
        let (expected, source) = expected(entry, epoch, manifest)?;
        let private = private.ok_or(Error::IntegrityFailed)?;
        if original.projection != serde_json::to_value(&expected)?
            || private.projection != serde_json::to_value(&source)?
        {
            return Err(Error::IntegrityFailed);
        }
        parents(c, key, &expected)?;
        fixed.insert(name);
        fixed.insert(source_name);
        entry.origin_present = true;
    }
    Ok(())
}

fn owned_writes(
    origin: &AuxiliaryOrigin,
    source: &AuxiliarySource,
) -> Result<[OwnedOriginWrite; 2]> {
    let write = |key, value, owner: InventoryAttribution| OwnedOriginWrite {
        key,
        value,
        inventory: CommitInventory {
            primary: owner.clone(),
            command: owner,
            companions: BTreeMap::new(),
            events: vec![],
        },
    };
    let owned = [
        write(
            origin.source_key(),
            serde_json::to_value(source)?,
            InventoryAttribution::project(origin.project.to_string()),
        ),
        write(
            origin.key(),
            serde_json::to_value(origin)?,
            protected(origin.project),
        ),
    ];
    if owned
        .iter()
        .any(|w| serde_json::to_vec(&w.value).map_or(true, |b| b.len() > METADATA_BYTES))
    {
        return Err(Error::InvalidInput);
    }
    Ok(owned)
}
/// Private derivative of the original sealed cached census. Only its retained
/// driver may call this after exact connection-stamp validation.
pub(super) struct PreparedAuxiliaryOrigin {
    origin: AuxiliaryOrigin,
    pub(super) lifecycle: ProjectionGuard,
    pub(super) writes: [OwnedOriginWrite; 2],
}
impl PreparedAuxiliaryOrigin {
    pub(super) fn recover_original(
        &self,
        c: &Connection,
        key: &[u8; 32],
    ) -> Result<Option<ArchiveAuxiliaryOriginReceipt>> {
        Ok(receipt(c, key, &self.origin)?.map(|value| result(&self.origin, value)))
    }
}
pub(super) fn retained_receipt(
    c: &Connection,
    key: &[u8; 32],
    census: &ArchiveDomainOriginCensus,
    entry: &ArchiveDomainAccountingRecord,
) -> Result<Option<ArchiveAuxiliaryOriginReceipt>> {
    let (origin, _) = expected(entry, census.epoch(), census.manifest_digest())?;
    Ok(receipt(c, key, &origin)?.map(|value| result(&origin, value)))
}
pub(super) fn prepare_retained(
    c: &Connection,
    key: &[u8; 32],
    census: &ArchiveDomainOriginCensus,
    entry: &ArchiveDomainAccountingRecord,
) -> Result<PreparedAuxiliaryOrigin> {
    let (origin, source) = expected(entry, census.epoch(), census.manifest_digest())?;
    parents(c, key, &origin)?;
    if receipt(c, key, &origin)?.is_some()
        || fixed_current(
            c,
            &origin.source_key(),
            &InventoryOwnership::project(origin.project.to_string()),
        )?
        .is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    let name = format!("project.lifecycle.v1.{}", origin.project);
    let lifecycle = ProjectionGuard {
        expected_revision: inventory::authenticated_latest_projection_in(c, &name)?
            .map_or(0, |p| p.result.revision),
        key: name,
    };
    request_claims::active_lifecycle(c, &lifecycle)?;
    let writes = owned_writes(&origin, &source)?;
    Ok(PreparedAuxiliaryOrigin {
        origin,
        lifecycle,
        writes,
    })
}

pub struct ArchiveAuxiliaryOriginIntent {
    census: ArchiveDomainOriginCensus,
    index: usize,
    origin: AuxiliaryOrigin,
    source: AuxiliarySource,
    lifecycle: ProjectionGuard,
}
impl ArchiveAuxiliaryOriginIntent {
    pub fn project_id(&self) -> Uuid {
        self.origin.project
    }
    pub fn domain_id(&self) -> Uuid {
        self.origin.domain
    }
    pub fn kind(&self) -> ArchiveDomainKind {
        self.origin.kind
    }
}
#[derive(Debug)]
pub struct ArchiveAuxiliaryOriginReceipt {
    pub project_id: Uuid,
    pub domain_id: Uuid,
    pub kind: ArchiveDomainKind,
    pub original_publication_id: Uuid,
    pub command_count: usize,
    pub receipt: CommitResult,
}
fn result(origin: &AuxiliaryOrigin, value: CommitResult) -> ArchiveAuxiliaryOriginReceipt {
    ArchiveAuxiliaryOriginReceipt {
        project_id: origin.project,
        domain_id: origin.domain,
        kind: origin.kind,
        original_publication_id: origin.first.publication,
        command_count: origin.commands.len(),
        receipt: value,
    }
}
fn recheck(
    c: &Connection,
    store: &Store,
    blobs: &BlobStore,
    census: &ArchiveDomainOriginCensus,
) -> Result<()> {
    census.authenticate(store)?;
    let current = accounting::capture(c, &store.key, store.archive_instance, blobs)?;
    if current.digest != census.digest
        || current.epoch != census.epoch
        || current.manifest_digest != census.manifest_digest
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
impl Store {
    pub fn prepare_archive_auxiliary_origin(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        census: ArchiveDomainOriginCensus,
        index: usize,
    ) -> Result<ArchiveAuxiliaryOriginIntent> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        recheck(&tx, self, blobs, &census)?;
        let entry = census.records().get(index).ok_or(Error::InvalidInput)?;
        let (origin, source) = expected(entry, census.epoch(), census.manifest_digest())?;
        parents(&tx, &self.key, &origin)?;
        let life = format!("project.lifecycle.v1.{}", origin.project);
        let lifecycle = ProjectionGuard {
            expected_revision: inventory::authenticated_latest_projection_in(&tx, &life)?
                .map_or(0, |p| p.result.revision),
            key: life,
        };
        request_claims::active_lifecycle(&tx, &lifecycle)?;
        tx.commit()?;
        Ok(ArchiveAuxiliaryOriginIntent {
            census,
            index,
            origin,
            source,
            lifecycle,
        })
    }
    /// Trusted native callback validates actual desktop DTOs; no Store calls.
    /// This only witnesses historical commands, never interprets their outcomes
    /// as execution settlement or creates fresh alias/request permission.
    pub fn publish_archive_auxiliary_origin(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        intent: &ArchiveAuxiliaryOriginIntent,
        validate: impl FnOnce(&ArchiveDomainAccountingRecord) -> Result<()>,
    ) -> Result<ArchiveAuxiliaryOriginReceipt> {
        self.publish_auxiliary_observed(dispatch, blobs, intent, validate, |_| Ok(()))
    }
    fn publish_auxiliary_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        intent: &ArchiveAuxiliaryOriginIntent,
        validate: impl FnOnce(&ArchiveDomainAccountingRecord) -> Result<()>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveAuxiliaryOriginReceipt> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        intent.census.authenticate(self)?;
        let mut c = self.lock()?;
        let before = crate::namespace_initialization::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        if let Some(old) = receipt(&tx, &self.key, &intent.origin)? {
            return Ok(result(&intent.origin, old));
        }
        recheck(&tx, self, blobs, &intent.census)?;
        request_claims::active_lifecycle(&tx, &intent.lifecycle)?;
        let entry = intent
            .census
            .records()
            .get(intent.index)
            .ok_or(Error::IntegrityFailed)?;
        let (origin, source) = expected(
            entry,
            intent.census.epoch(),
            intent.census.manifest_digest(),
        )?;
        if origin != intent.origin || source != intent.source {
            return Err(Error::IntegrityFailed);
        }
        if fixed_current(
            &tx,
            &origin.source_key(),
            &InventoryOwnership::project(origin.project.to_string()),
        )?
        .is_some()
        {
            return Err(Error::IntegrityFailed);
        }
        let owned = owned_writes(&origin, &source)?;
        let writes = owned
            .iter()
            .map(OwnedOriginWrite::prepared)
            .collect::<Result<Vec<_>>>()?;
        let bytes = writes.iter().try_fold(0usize, |sum, w| {
            sum.checked_add(w.commit_bytes).ok_or(Error::InvalidInput)
        })?;
        if bytes > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        writes[0].check_batch_dependencies(&[&writes[1]])?;
        validate(entry)?;
        for write in &writes {
            if write.apply(&tx, &self.key, &mut observer)?.duplicate {
                return Err(Error::IntegrityFailed);
            }
        }
        let saved = receipt(&tx, &self.key, &origin)?.ok_or(Error::IntegrityFailed)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        let originals: Vec<_> = writes.iter().map(|write| write.command_id).collect();
        self.advance_namespace_cache_after_native_batch(&c, before, &originals);
        observer(observation::CommitBoundary::Committed)?;
        Ok(result(
            &origin,
            CommitResult {
                duplicate: false,
                ..saved
            },
        ))
    }
    /// Protected historical receipt only, usable after private source loss.
    /// Missing original proof is recovery, never an unused-command observation.
    pub fn read_archive_auxiliary_origin(
        &self,
        dispatch: &DispatchGuard<'_>,
        project: Uuid,
        kind: ArchiveDomainKind,
        domain: Uuid,
    ) -> Result<ArchiveAuxiliaryOriginReceipt> {
        self.dispatch_gate.validate(dispatch)?;
        if !supported(kind) || project.is_nil() || domain.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let name = origin_key(project, kind, domain);
        let proof = fixed_original(&tx, &name, &protected(project).ownership)?
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        let origin: AuxiliaryOrigin = serde_json::from_value(proof.projection)?;
        if origin.project != project || origin.kind != kind || origin.domain != domain {
            return Err(Error::IntegrityFailed);
        }
        let saved = receipt(&tx, &self.key, &origin)?.ok_or(Error::IntegrityFailed)?;
        tx.commit()?;
        Ok(result(&origin, saved))
    }
}
#[cfg(test)]
#[path = "ordinary_archive_auxiliary_origins_tests.rs"]
mod tests;
