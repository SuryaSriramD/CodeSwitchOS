//! Closed historical metadata-only backup cut. This does not certify live
//! native exclusion: the unpublished startup worker must retain that separately.
//! No saved record or empty visible activity map constructs this owner.
use super::*;
use crate::commit_engine::execution_receipts::census_range::fresh_archive;
const COHORT: &str = "release.cohort.enrollment.v1";
const COHORT_COMMAND: &str = "release-cohort:enrollment:v1";
const ADMISSION: &str = "execution.admission.v1";

pub struct ProviderMetadataBackupCut {
    instance: Uuid,
    stamp: (u64, u64),
    core: (Uuid, u64, u64),
    files: crate::blobs::inventory::Inventory,
    directory: String,
    source: String,
}
impl ProviderMetadataBackupCut {
    /// The original source remains frozen through the backup. This performs no
    /// scan, reconstructs no producer, and accepts only the same actual Store.
    pub fn revalidate_with_dispatch(&self, store: &Store, gate: &DispatchGuard<'_>) -> Result<()> {
        store.validate_dispatch_guard(gate)?;
        if self.instance != store.archive_instance || self.files.binding()? != self.directory {
            return Err(Error::IntegrityFailed);
        }
        let c = store.lock()?;
        if stamp(&c)? != self.stamp || self.source.len() != 64 {
            return Err(Error::IntegrityFailed);
        }
        store.validate_dispatch_guard(gate)
    }
    pub fn core_revision(&self) -> u64 {
        self.core.2
    }
}
impl Store {
    /// Accepts at most eight fixed metadata originals plus their complete
    /// physical reverse closure. Prior effects, unknown families, legacy
    /// ownership, content blobs and activated domains remain unavailable.
    pub fn prepare_provider_metadata_backup_cut_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        blobs: &BlobStore,
        native_core: (Uuid, u64),
    ) -> Result<ProviderMetadataBackupCut> {
        self.validate_dispatch_guard(gate)?;
        blobs.validate_fresh_archive_location(self, gate)?;
        let mut b = Budget::new();
        let mut files = blobs.open_inventory(&self.key)?;
        if files.next(&self.key, &mut |n| b.charge(n))?.is_some() {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let directory = files.binding()?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        fresh::dormant(&tx, &mut b)?;
        let originals = fresh_archive::metadata_originals(&tx, &self.key, &mut |n| b.charge(n))?;
        if originals.first().map(|(p, q)| (p.as_str(), q.as_str()))
            != Some((COHORT, COHORT_COMMAND))
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        original_companion::charge_original(&tx, COHORT, COHORT_COMMAND, &mut |n| b.charge(n))?;
        let (_, anchor) = crate::release_cohort::archive_bootstrap_original(&tx, &self.key)?;
        if execution_receipts::fresh_creation_anchor(&tx, &self.key)? != anchor {
            return Err(Error::IntegrityFailed);
        }
        let mut core = (Uuid::nil(), 0, 0);
        let mut registry = Registry {
            revision: 0,
            connections: vec![],
        };
        let mut admission = false;
        for (primary, command) in originals.iter().skip(1) {
            match primary.as_str() {
                CORE => core = core_original(&tx, &self.key, command, core, &mut b)?,
                SELECTED if core.2 > 0 => {
                    registry = provider_original(&tx, &self.key, command, registry, &mut b)?;
                }
                ADMISSION if core.2 > 0 && !admission => {
                    empty_admission(&tx, &self.key, command, core.2, &mut b)?;
                    admission = true;
                }
                _ => return Err(Error::RequestClaimArchiveUnavailable),
            }
        }
        if core.0 != native_core.0 || core.1 != native_core.1 || core.2 == 0 {
            return Err(Error::IntegrityFailed);
        }
        let selected: Vec<_> = originals
            .iter()
            .map(|(p, q)| (p.as_str(), q.as_str()))
            .collect();
        b.charge(selected.len() * 32)?;
        let source = fresh_archive::authenticate(&tx, &self.key, &selected, &mut |n| b.charge(n))?;
        b.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before || files.binding()? != directory {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(ProviderMetadataBackupCut {
            instance: self.archive_instance,
            stamp: before,
            core,
            files,
            directory,
            source,
        })
    }
}
fn exact(c: &Connection, primary: &str, command: &str, b: &mut Budget) -> Result<CommandEvidence> {
    let evidence = fresh_archive::metadata_original(c, primary, command, &mut |n| b.charge(n))?;
    original_companion::charge_original(c, primary, command, &mut |n| b.charge(n))?;
    let original = inventory::authenticated_command_projection_in(c, primary, command)?
        .ok_or(Error::IntegrityFailed)?;
    if original.ownership != app().ownership {
        return Err(Error::IntegrityFailed);
    }
    if evidence.projection != original.projection || evidence.result != original.result {
        return Err(Error::IntegrityFailed);
    }
    Ok(evidence)
}
fn authenticate(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    command: &str,
    original: &CommandEvidence,
    b: &mut Budget,
) -> Result<()> {
    b.charge(
        original
            .events
            .len()
            .checked_mul(MAX_VALUE)
            .ok_or(Error::InvalidInput)?,
    )?;
    let events: Vec<_> = original
        .events
        .iter()
        .map(|e| NewEvent {
            project_id: e.project_id.clone(),
            kind: e.kind.clone(),
            payload: e.payload.clone(),
        })
        .collect();
    b.charge(
        events
            .len()
            .checked_mul(MAX_VALUE)
            .ok_or(Error::InvalidInput)?,
    )?;
    let inventory = CommitInventory {
        primary: app(),
        command: app(),
        events: vec![app(); events.len()],
        companions: Default::default(),
    };
    let prepared = PreparedCommit::new(
        primary,
        original
            .result
            .revision
            .checked_sub(1)
            .ok_or(Error::IntegrityFailed)?,
        command,
        &original.projection,
        &events,
        &[],
        &[],
        Some(&inventory),
        0,
    )?;
    execution_receipts::authenticate_guarded_witness_charged(c, key, &prepared, &mut |n| {
        b.charge(n)
    })
}
fn core_original(
    c: &Connection,
    key: &[u8; 32],
    command: &str,
    prior: (Uuid, u64, u64),
    b: &mut Budget,
) -> Result<(Uuid, u64, u64)> {
    let original = exact(c, CORE, command, b)?;
    let revision = prior.2.checked_add(1).ok_or(Error::InvalidInput)?;
    let generation = prior.1.checked_add(1).ok_or(Error::InvalidInput)?;
    let instance: Uuid = serde_json::from_value(
        original
            .projection
            .pointer("/snapshot/coreInstance")
            .cloned()
            .ok_or(Error::IntegrityFailed)?,
    )?;
    let expected = serde_json::json!({"snapshot":{"revision":revision,"coreGeneration":generation,"coreInstance":instance,"lastWriterGeneration":0,"runs":{}},"digest":hash(&serde_json::to_vec(&("beginCore",command,prior.2))?)});
    if instance.is_nil()
        || instance == prior.0
        || original.result.revision != revision
        || original.projection != expected
        || original.events.len() != 1
    {
        return Err(Error::IntegrityFailed);
    }
    let event = &original.events[0];
    if event.project_id != "application:execution"
        || event.kind != "executionAuthorityChanged"
        || event.payload
            != serde_json::json!({"type":"coreStarted","coreGeneration":generation,"coreInstance":instance})
    {
        return Err(Error::IntegrityFailed);
    }
    authenticate(c, key, CORE, command, &original, b)?;
    Ok((instance, generation, revision))
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Registry {
    revision: u64,
    connections: Vec<Account>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Account {
    id: String,
    provider: String,
    account_fingerprint: String,
    account_label: Option<String>,
    auth_mode: String,
    version: String,
    connected_at: String,
    last_observed_at: String,
    status: String,
    generation: u64,
    execution_eligible: bool,
    detail: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    registry: Registry,
    digest: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Command<'a> {
    command_id: &'a str,
    expected_revision: u64,
    actor: Value,
    operation: Operation<'a>,
}
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Operation<'a> {
    Connect {
        provider: &'a str,
        expected_fingerprint: &'a str,
        expected_runtime_version: &'a str,
    },
    Disconnect {
        provider: &'a str,
    },
}
fn provider_original(
    c: &Connection,
    key: &[u8; 32],
    command: &str,
    mut previous: Registry,
    b: &mut Budget,
) -> Result<Registry> {
    let original = exact(c, SELECTED, command, b)?;
    let body: Body = serde_json::from_value(original.projection.clone())?;
    if serde_json::to_value(&body)? != original.projection {
        return Err(Error::IntegrityFailed);
    }
    if command.is_empty()
        || command.len() > 128
        || body.registry.connections.len() > 2
        || original.events.len() != 1
        || original.result.revision
            != previous
                .revision
                .checked_add(1)
                .ok_or(Error::InvalidInput)?
        || body.registry.revision != original.result.revision
    {
        return Err(Error::IntegrityFailed);
    }
    let event = &original.events[0];
    let next: Account = serde_json::from_value(
        event
            .payload
            .get("connection")
            .cloned()
            .ok_or(Error::IntegrityFailed)?,
    )?;
    let id = Uuid::parse_str(&next.id).map_err(|_| Error::IntegrityFailed)?;
    if event.project_id != "application:connections"
        || id.is_nil()
        || id.to_string() != next.id
        || !matches!(next.provider.as_str(), "claude" | "codex")
        || next.auth_mode != "subscription"
        || next.execution_eligible
        || !digest(&next.account_fingerprint)
        || next.version.is_empty()
        || next.version.len() > 256
        || next.account_label.as_ref().is_some_and(|s| s.len() > 800)
        || next.connected_at.len() > 128
        || next.last_observed_at.len() > 128
    {
        return Err(Error::IntegrityFailed);
    }
    let old = previous
        .connections
        .iter()
        .find(|a| a.provider == next.provider);
    if next.generation
        != old
            .map_or(Some(1), |a| a.generation.checked_add(1))
            .ok_or(Error::InvalidInput)?
    {
        return Err(Error::IntegrityFailed);
    }
    let operation = match event.kind.as_str() {
        "providerConnectionBound" => {
            if next.status!="connected" || next.detail!="Application binding saved. Billing precedence, sandbox controls and native execution remain unqualified." || event.payload!=serde_json::json!({"previous":old,"connection":next,"inferenceCalls":0,"historyImported":0}) { return Err(Error::IntegrityFailed); }
            Operation::Connect {
                provider: &next.provider,
                expected_fingerprint: &next.account_fingerprint,
                expected_runtime_version: &next.version,
            }
        }
        "providerConnectionDisconnected" => {
            let old = old.ok_or(Error::IntegrityFailed)?;
            let mut expected = old.clone();
            expected.generation = next.generation;
            expected.status = "disconnected".into();
            expected.execution_eligible = false;
            expected.detail="Disconnected from CodeSwitchOS. Official runtime login and history were not changed.".into();
            if old.status != "connected"
                || next != expected
                || event.payload
                    != serde_json::json!({"previous":old,"connection":next,"providerLogout":false,"inferenceCalls":0})
            {
                return Err(Error::IntegrityFailed);
            }
            Operation::Disconnect {
                provider: &next.provider,
            }
        }
        _ => return Err(Error::IntegrityFailed),
    };
    if body.digest
        != hash(&serde_json::to_vec(&Command {
            command_id: command,
            expected_revision: previous.revision,
            actor: serde_json::json!({"role":"user"}),
            operation,
        })?)
    {
        return Err(Error::IntegrityFailed);
    }
    if next.status == "connected" {
        previous.connections.retain(|a| a.provider != next.provider);
        previous.connections.push(next);
    } else {
        let selected = previous
            .connections
            .iter_mut()
            .find(|a| a.provider == next.provider)
            .ok_or(Error::IntegrityFailed)?;
        *selected = next;
    }
    previous.revision = body.registry.revision;
    if previous != body.registry {
        return Err(Error::IntegrityFailed);
    }
    authenticate(c, key, SELECTED, command, &original, b)?;
    Ok(body.registry)
}
fn empty_admission(
    c: &Connection,
    key: &[u8; 32],
    command: &str,
    core_revision: u64,
    b: &mut Budget,
) -> Result<()> {
    let selection = NativeNamespaceSelection::Admission;
    let suffix = command
        .strip_prefix("native-admission-bootstrap:v1:")
        .ok_or(Error::IntegrityFailed)?;
    let original = Uuid::parse_str(suffix).map_err(|_| Error::IntegrityFailed)?;
    if original.is_nil() || original.get_version_num() != 4 || original.to_string() != suffix {
        return Err(Error::IntegrityFailed);
    }
    let proof = exact(c, ADMISSION, command, b)?;
    let control = selection.bootstrap()?;
    b.charge(MAX_VALUE)?;
    let (revision, json): (u64, String) = c.query_row(
        "SELECT revision,value_json FROM projections WHERE projection_key=?1",
        [&control],
        |r| Ok((r.get(0)?, bounded_text(r, 1, MAX_VALUE)?)),
    )?;
    let record: Bootstrap = serde_json::from_str(&json)?;
    let guards = vec![ProjectionGuard {
        key: CORE.into(),
        expected_revision: core_revision,
    }];
    let value = serde_json::json!({"revision":1,"lastCommandDigest":hash(&serde_json::to_vec(&("CodeSwitchOS/native-admission-bootstrap/v1",original,&record.source_digest))?),"policies":{},"accountLimits":{},"profiles":{},"acknowledgments":{},"attempts":{}});
    if revision != 1
        || proof.result.revision != 1
        || proof.projection != value
        || !proof.events.is_empty()
        || record.format != 1
        || record.domain != selection.domain()
        || record.original != original
        || record.store_instance.is_nil()
        || record.selected_key_digest != hash(ADMISSION.as_bytes())
        || !digest(&record.source_digest)
        || record.guards != guards
        || record.recipe_digest
            != hash(&serde_json::to_vec(&(
                "CodeSwitchOS/native-namespace-recipe/v1",
                ADMISSION,
                command,
                &value,
                &guards,
            ))?)
    {
        return Err(Error::IntegrityFailed);
    }
    let update = ProjectionUpdate {
        key: control.clone(),
        expected_revision: 0,
        value: serde_json::to_value(record)?,
    };
    let inventory = CommitInventory {
        primary: app(),
        command: app(),
        events: vec![],
        companions: [(control, app())].into(),
    };
    let updates = [update];
    let prepared = PreparedCommit::new(
        ADMISSION,
        0,
        command,
        &value,
        &[],
        &updates,
        &guards,
        Some(&inventory),
        0,
    )?;
    execution_receipts::authenticate_guarded_witness_charged(c, key, &prepared, &mut |n| {
        b.charge(n)
    })
}
#[cfg(test)]
#[path = "namespace_provider_connections_metadata_tests.rs"]
mod tests;
impl Store {
    /// Lost publication reply recovery for one exact native backup request.
    /// Historical original only; the caller must separately recollect currentness.
    pub fn read_provider_metadata_upgrade_original_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        request: Uuid,
    ) -> Result<Option<Projection>> {
        self.validate_dispatch_guard(gate)?;
        if request.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        if !verify(&tx, &self.key)? {
            tx.commit()?;
            return Ok(None);
        }
        let mut b = Budget::new();
        original_companion::charge_original(&tx, KEY, COMMAND, &mut |n| b.charge(n))?;
        let activation = inventory::authenticated_command_projection_in(&tx, KEY, COMMAND)?
            .ok_or(Error::IntegrityFailed)?;
        let saved: Activation = serde_json::from_value(activation.projection)?;
        if !matches!(saved.recovery,Recovery::Backup{request:original,..} if original==request) {
            return Err(Error::IntegrityFailed);
        }
        original_companion::charge_original(&tx, SELECTED, &saved.registry_original, &mut |n| {
            b.charge(n)
        })?;
        let source = inventory::authenticated_command_projection_in(
            &tx,
            SELECTED,
            &saved.registry_original,
        )?
        .ok_or(Error::IntegrityFailed)?;
        if source.result.revision != saved.registry_revision
            || hash(&serde_json::to_vec(&source.projection)?) != saved.registry_digest
        {
            return Err(Error::IntegrityFailed);
        }
        b.charge(0)?;
        tx.commit()?;
        Ok(Some(Projection {
            revision: source.result.revision,
            value: source.projection,
        }))
    }
}
