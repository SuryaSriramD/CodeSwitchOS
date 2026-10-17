//! Advisory ownership indexed atomically with writes. A complete SQL inventory
//! is not proof of stopped work, blob reachability or permission to erase data.
use super::*;
pub use direct_chat_keys::{
    CapturedReservationCommand, NativeReservationFamily, NativeReservationKeyObservation,
};
pub use direct_chat_keys::{OrdinarySendStartFamily, OrdinarySendStartObservation};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::time::Instant;

const RECORD_LIMIT: usize = 4096;
const READ_BYTES: usize = 32 * 1024 * 1024;
const METADATA_BYTES: usize = 1024 * 1024;
const RESOURCE_LIMIT: usize = 4096;
const BINDINGS_BYTES: usize = 128 * 1024;
// Capture's existing maximum is ceil((4 GiB + 16 MiB metadata + 16 bytes) /
// 8 MiB) = 515 chunks, plus one excluded original-repository reference. Keep
// the same bound in writes, authenticated receipts and both reader paths.
const RECORD_RESOURCE_LIMIT: usize = 516;

/// Original command bytes authenticated against their retained inventory proof.
/// This is read evidence, never execution or deletion authority.
#[derive(Clone, Debug)]
pub struct AuthenticatedCommandProjection {
    pub projection: Value,
    pub result: CommitResult,
    pub ownership: InventoryOwnership,
}

/// One bounded snapshot proving that a primary projection equals its latest
/// retained original command and that both inventory attributions agree.
/// Historical read evidence only; never execution or deletion authority.
#[derive(Clone, Debug)]
pub struct AuthenticatedLatestProjection {
    pub command_id: String,
    pub projection: Value,
    pub result: CommitResult,
    pub ownership: InventoryOwnership,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InventoryOwnership {
    /// Explicit application data may also contain the listed projects.
    pub application: bool,
    /// Canonical, sorted, distinct project UUIDs supplied by trusted domain code.
    pub projects: Vec<String>,
}
impl InventoryOwnership {
    pub fn project(project: impl Into<String>) -> Self {
        Self {
            application: false,
            projects: vec![project.into()],
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub enum InventoryResourceKind {
    Blob,
    OriginalRepository,
    ProviderOwnedStore,
    ManagedResource,
    Export,
}
impl InventoryResourceKind {
    fn key(self) -> &'static str {
        match self {
            Self::Blob => "blob",
            Self::OriginalRepository => "originalRepository",
            Self::ProviderOwnedStore => "providerOwnedStore",
            Self::ManagedResource => "managedResource",
            Self::Export => "export",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InventoryResource {
    pub kind: InventoryResourceKind,
    /// Opaque domain identity or plaintext blob SHA256, never an executable path.
    pub identity: String,
    pub bytes: Option<u64>,
}
impl InventoryResource {
    pub fn blob(reference: &BlobRef) -> Self {
        Self {
            kind: InventoryResourceKind::Blob,
            identity: reference.hash.clone(),
            bytes: Some(reference.size),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InventoryAttribution {
    pub ownership: InventoryOwnership,
    pub resources: Vec<InventoryResource>,
}
impl InventoryAttribution {
    pub fn project(project: impl Into<String>) -> Self {
        Self {
            ownership: InventoryOwnership::project(project),
            resources: vec![],
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitInventory {
    pub primary: InventoryAttribution,
    pub companions: BTreeMap<String, InventoryAttribution>,
    pub command: InventoryAttribution,
    pub events: Vec<InventoryAttribution>,
}
impl CommitInventory {
    pub fn project(project: &str, events: usize) -> Self {
        let attribution = InventoryAttribution::project(project);
        Self {
            primary: attribution.clone(),
            companions: BTreeMap::new(),
            command: attribution.clone(),
            events: vec![attribution; events],
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub enum InventoryRecordKind {
    Projection,
    Command,
    Event,
}
impl InventoryRecordKind {
    fn key(self) -> &'static str {
        match self {
            Self::Projection => "projection",
            Self::Command => "command",
            Self::Event => "event",
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum InventoryDisposition {
    ProjectExclusive,
    Shared,
    OtherProject,
    Application,
    Unmapped,
    Stale,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InventoryRecordSummary {
    pub kind: InventoryRecordKind,
    pub id: String,
    pub content_hash: String,
    pub disposition: InventoryDisposition,
    pub ownership: Option<InventoryOwnership>,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InventoryResourceSummary {
    pub resource: InventoryResource,
    pub referenced_by_projects: Vec<String>,
    /// A paged summary retains at most 64 distinct project IDs. Every exact
    /// reference remains available in its page even when this list is partial.
    pub referenced_projects_complete: bool,
    pub referenced_by_application: bool,
    pub reference_count: usize,
    pub shared: bool,
    pub ownership_coverage_complete: bool,
    pub physical_state_verified: bool,
}
/// Read-only result built from one database snapshot. No Deserialize or deletion
/// capability exists. All fields remain advisory input to a future domain preview.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDeletionInventory {
    pub version: u8,
    pub project_id: String,
    pub records: Vec<InventoryRecordSummary>,
    pub resources: Vec<InventoryResourceSummary>,
    pub unmapped_records: usize,
    pub stale_records: usize,
    pub orphan_inventory_records: usize,
    pub auxiliary_rows: usize,
    pub auxiliary_digest: String,
    pub inventory_commit_records: usize,
    pub sql_mapping_complete: bool,
    pub domain_coverage_complete: bool,
    pub live_work_settled: bool,
    pub physical_blob_inventory_complete: bool,
    pub confirmation_available: bool,
    pub digest: String,
}

impl Store {
    /// New callers bind ownership into request identity. Existing commit APIs and
    /// pre-v3 receipt fingerprints are unchanged. A legacy duplicate must be
    /// authenticated by its domain before this API, never silently reclassified.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_with_inventory(
        &self,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        projection: &Value,
        events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        inventory: &CommitInventory,
    ) -> Result<CommitResult> {
        let gate = self.dispatch_guard()?;
        self.commit_with_inventory_with_dispatch(
            &gate,
            key,
            expected_revision,
            command_id,
            projection,
            events,
            updates,
            guards,
            inventory,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn commit_with_inventory_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        projection: &Value,
        events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        inventory: &CommitInventory,
    ) -> Result<CommitResult> {
        self.commit_observed_with_inventory(
            gate,
            key,
            expected_revision,
            command_id,
            projection,
            events,
            updates,
            guards,
            Some(inventory),
            |_| Ok(()),
        )
    }
    /// Harness-only inventory instrumentation through the actual common commit.
    /// An error at Committed is a lost reply; this never authorizes dispatch.
    #[cfg(feature = "fault-injection")]
    #[allow(clippy::too_many_arguments)]
    pub fn commit_with_inventory_and_observer(
        &self,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        projection: &Value,
        events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        inventory: &CommitInventory,
        observer: impl FnMut(crate::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        let gate = self.dispatch_guard()?;
        self.commit_observed_with_inventory(
            &gate,
            key,
            expected_revision,
            command_id,
            projection,
            events,
            updates,
            guards,
            Some(inventory),
            observer,
        )
    }
    /// Authenticate one projection's current owner and revision without decoding
    /// its content. Unknown/stale mappings fail closed. This is metadata only,
    /// not permission to erase data or a physical-resource cleanup certificate.
    pub fn projection_revision_with_ownership(
        &self,
        key: &str,
    ) -> Result<Option<(u64, InventoryOwnership)>> {
        validate_id(key)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = projection_revision_with_ownership_in(&tx, key)?;
        tx.commit()?;
        Ok(value)
    }

    /// Authenticate a current PRIMARY head against the latest retained original
    /// command in one read snapshot. Companion-only updates are unsupported and
    /// fail closed. Only absence of head, command and retained head inventory is
    /// legacy absence; deleting a mutable lifecycle head cannot recreate it.
    pub fn authenticated_latest_projection(
        &self,
        key: &str,
    ) -> Result<Option<AuthenticatedLatestProjection>> {
        validate_id(key)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = authenticated_latest_projection_in(&tx, key)?;
        tx.commit()?;
        Ok(value)
    }

    /// Authenticate one immutable event's actual bytes and original owner.
    /// Candidate index ownership alone is insufficient for an evidence read.
    pub fn event_ownership(&self, sequence: u64) -> Result<Option<InventoryOwnership>> {
        if sequence == 0 || sequence > i64::MAX as u64 {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = event_ownership_in(&tx, sequence)?;
        tx.commit()?;
        Ok(value)
    }

    /// Read a bounded original command projection and its result in the same
    /// transaction that authenticates their bytes and original attribution.
    /// Unlike a candidate command index, the returned revision can establish
    /// ordering within its projection. Referenced events require their own reads.
    pub fn authenticated_command_projection(
        &self,
        key: &str,
        command_id: &str,
    ) -> Result<Option<AuthenticatedCommandProjection>> {
        validate_id(key)?;
        validate_id(command_id)?;
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = authenticated_command_projection_in(&tx, key, command_id)?;
        tx.commit()?;
        Ok(value)
    }
}

/// One-snapshot primitive shared by native archive publication and exact reads.
pub(super) fn authenticated_latest_projection_in(
    tx: &Connection,
    key: &str,
) -> Result<Option<AuthenticatedLatestProjection>> {
    authenticated_latest_projection_bounded_in(tx, key, METADATA_BYTES)
}

/// Internal private-content reader; public metadata readers keep their original1MiB cap.
pub(super) fn authenticated_latest_projection_bounded_in(
    tx: &Connection,
    key: &str,
    body_limit: usize,
) -> Result<Option<AuthenticatedLatestProjection>> {
    if !(METADATA_BYTES..=MAX_COMMIT_BYTES).contains(&body_limit) {
        return Err(Error::InvalidInput);
    }
    let id = crate::latest_command::latest_command_id_in(tx, key)?;
    let current = tx
        .query_row(
            "SELECT revision,value_json FROM projections WHERE projection_key=?1",
            [key],
            |r| Ok((r.get::<_, u64>(0)?, bounded_text(r, 1, body_limit)?)),
        )
        .optional()?;
    let value = match (id, current) {
        (None, None) => {
            if tx.query_row("SELECT EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1)", [key], |r| r.get::<_,bool>(0))? { return Err(Error::IntegrityFailed); }
            None
        }
        (Some(command_id), Some((revision, json))) => {
            let proof =
                authenticated_command_projection_bounded_in(tx, key, &command_id, body_limit)?
                    .ok_or(Error::IntegrityFailed)?;
            let value: Value = serde_json::from_str(&json)?;
            if proof.result.revision != revision
                || proof.projection != value
                || projection_revision_with_ownership_in(tx, key)?
                    != Some((revision, proof.ownership.clone()))
            {
                return Err(Error::IntegrityFailed);
            }
            Some(AuthenticatedLatestProjection {
                command_id,
                projection: value,
                result: proof.result,
                ownership: proof.ownership,
            })
        }
        _ => return Err(Error::IntegrityFailed),
    };
    Ok(value)
}

pub(super) fn projection_revision_with_ownership_in(
    tx: &Connection,
    key: &str,
) -> Result<Option<(u64, InventoryOwnership)>> {
    let revision: Option<u64> = tx
        .query_row(
            "SELECT revision FROM projections WHERE projection_key=?1",
            [key],
            |row| row.get(0),
        )
        .optional()?;
    let Some(revision) = revision else {
        return Ok(None);
    };
    if revision == 0 || revision > i64::MAX as u64 {
        return Err(Error::IntegrityFailed);
    }
    let saved = tx.query_row("SELECT content_hash, ownership_json, origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1", [key], |row| Ok((bounded_text(row, 0, 64)?, bounded_text(row, 1, 4096)?, bounded_text(row, 2, 256)?))).optional()?.ok_or(Error::IntegrityFailed)?;
    let mut budget = ReadBudget::new();
    if record_hash(tx, InventoryRecordKind::Projection, key, &mut budget)?.as_ref()
        != Some(&saved.0)
    {
        return Err(Error::IntegrityFailed);
    }
    let attribution = authenticated_attribution(
        tx,
        InventoryRecordKind::Projection,
        key,
        &saved.2,
        &mut budget,
    )?;
    if serde_json::from_str::<InventoryOwnership>(&saved.1)? != attribution.ownership {
        return Err(Error::IntegrityFailed);
    }
    budget.check()?;
    Ok(Some((revision, attribution.ownership)))
}

/// Additional check for authority metadata that must survive content cleanup.
/// Callers authenticate the record bytes first and retain their dispatch guard.
pub(super) fn metadata_only_attribution_in(
    tx: &Connection,
    kind: InventoryRecordKind,
    id: &str,
) -> Result<bool> {
    Ok(retained_attribution_in(tx, kind, id)?.resources.is_empty())
}

/// Read the retained attribution after the caller authenticates actual record
/// bytes in this same snapshot. Never use the result alone as record authority.
pub(super) fn retained_attribution_in(
    tx: &Connection,
    kind: InventoryRecordKind,
    id: &str,
) -> Result<InventoryAttribution> {
    let origin: String = tx.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2", params![kind.key(), id], |r| bounded_text(r, 0, 256)).optional()?.ok_or(Error::IntegrityFailed)?;
    let mut budget = ReadBudget::new();
    let attribution = authenticated_attribution(tx, kind, id, &origin, &mut budget)?;
    budget.check()?;
    Ok(attribution)
}

/// Same-snapshot authentication for native atomic storage extensions.
pub(super) fn authenticated_command_projection_in(
    tx: &Connection,
    key: &str,
    command_id: &str,
) -> Result<Option<AuthenticatedCommandProjection>> {
    authenticated_command_projection_bounded_in(tx, key, command_id, METADATA_BYTES)
}

/// Same proofs/aggregate budget as metadata reads, with a bounded private-body allowance.
pub(super) fn authenticated_command_projection_bounded_in(
    tx: &Connection,
    key: &str,
    command_id: &str,
    body_limit: usize,
) -> Result<Option<AuthenticatedCommandProjection>> {
    if !(METADATA_BYTES..=MAX_COMMIT_BYTES).contains(&body_limit) {
        return Err(Error::InvalidInput);
    }
    let mut budget = ReadBudget::new();
    let Some(hash) = record_hash(tx, InventoryRecordKind::Command, command_id, &mut budget)? else {
        // Retained original ownership/binding cannot be interpreted as an
        // unused command merely because its body disappeared. Both probes use
        // exact primary keys; no lifetime inventory scan is needed.
        let retained: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='command' AND record_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1)",
            [command_id], |row| row.get(0),
        )?;
        return if retained {
            Err(Error::IntegrityFailed)
        } else {
            Ok(None)
        };
    };
    let saved = tx.query_row("SELECT content_hash, ownership_json, origin_command_id FROM data_inventory_records WHERE record_kind='command' AND record_id=?1", [command_id], |row| Ok((bounded_text(row, 0, 64)?, bounded_text(row, 1, 4096)?, bounded_text(row, 2, 256)?))).optional()?.ok_or(Error::IntegrityFailed)?;
    if hash != saved.0 {
        return Err(Error::IntegrityFailed);
    }
    let attribution = authenticated_attribution(
        tx,
        InventoryRecordKind::Command,
        command_id,
        &saved.2,
        &mut budget,
    )?;
    if serde_json::from_str::<InventoryOwnership>(&saved.1)? != attribution.ownership {
        return Err(Error::IntegrityFailed);
    }
    let (stored_key, projection, result) = tx.query_row(
        "SELECT projection_key, projection_json, result_json FROM commands WHERE command_id=?1",
        [command_id],
        |row| {
            Ok((
                bounded_text(row, 0, 256)?,
                bounded_text(row, 1, body_limit)?,
                bounded_text(row, 2, 1024)?,
            ))
        },
    )?;
    budget.add(stored_key.len() + projection.len() + result.len())?;
    if stored_key != key {
        return Err(Error::IdempotencyConflict);
    }
    let result: CommitResult = serde_json::from_str(&result)?;
    if result.revision == 0 || result.revision > i64::MAX as u64 || result.duplicate {
        return Err(Error::IntegrityFailed);
    }
    let value = AuthenticatedCommandProjection {
        projection: serde_json::from_str(&projection)?,
        result,
        ownership: attribution.ownership,
    };
    budget.check()?;
    Ok(Some(value))
}

impl Store {
    /// All SQL rows are scanned, so unmapped data from a namespace with unknown
    /// project ownership is visible and blocks coverage. No content is returned.
    /// Fails rather than truncating at 4096 records / 32MiB / five seconds.
    pub fn project_deletion_inventory(&self, project_id: &str) -> Result<ProjectDeletionInventory> {
        project(project_id)?;
        let mut connection = self.lock()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = ReadBudget::new();
        // Bound the index itself before any orphan/join count. Otherwise a
        // corrupt or very large index could make an apparently bounded preview
        // scan unbounded rows while searching for its first orphan.
        for sql in [
            "SELECT count(*) FROM (SELECT 1 FROM data_inventory_records LIMIT 4097)",
            "SELECT count(*) FROM (SELECT 1 FROM data_inventory_commits LIMIT 4097)",
        ] {
            let n: usize = transaction.query_row(sql, [], |r| r.get(0))?;
            if n > RECORD_LIMIT {
                return Err(Error::InvalidInput);
            }
        }
        let references: usize = transaction.query_row(
            "SELECT count(*) FROM (SELECT 1 FROM data_inventory_references LIMIT 16385)",
            [],
            |r| r.get(0),
        )?;
        if references > 16384 {
            return Err(Error::InvalidInput);
        }
        let mut records = Vec::new();
        let mut resources: BTreeMap<(InventoryResourceKind, String), InventoryResourceSummary> =
            BTreeMap::new();
        let mut present = BTreeSet::new();
        for kind in [
            InventoryRecordKind::Projection,
            InventoryRecordKind::Command,
            InventoryRecordKind::Event,
        ] {
            let sql = match kind {
                InventoryRecordKind::Projection => {
                    "SELECT projection_key FROM projections ORDER BY projection_key LIMIT 4097"
                }
                InventoryRecordKind::Command => {
                    "SELECT command_id FROM commands ORDER BY command_id LIMIT 4097"
                }
                InventoryRecordKind::Event => {
                    "SELECT CAST(sequence AS TEXT) FROM events ORDER BY sequence LIMIT 4097"
                }
            };
            let mut stmt = transaction.prepare(sql)?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                budget.check()?;
                if records.len() == RECORD_LIMIT {
                    return Err(Error::InvalidInput);
                }
                let id = bounded_text(row, 0, 256)?;
                let content_hash = record_hash(&transaction, kind, &id, &mut budget)?
                    .ok_or(Error::IntegrityFailed)?;
                present.insert((kind.key().to_string(), id.clone()));
                let stored = transaction.query_row("SELECT content_hash, ownership_json, origin_command_id FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",params![kind.key(),id],|r| Ok((bounded_text(r,0,64)?,bounded_text(r,1,4096)?,bounded_text(r,2,256)?))).optional()?;
                let (disposition, ownership) = match stored {
                    None => (InventoryDisposition::Unmapped, None),
                    Some((saved, _, _)) if saved != content_hash => {
                        (InventoryDisposition::Stale, None)
                    }
                    Some((_, json, origin)) => {
                        let expected = authenticated_attribution(
                            &transaction,
                            kind,
                            &id,
                            &origin,
                            &mut budget,
                        )?;
                        let owners: InventoryOwnership = serde_json::from_str(&json)?;
                        validate_owners(&owners)?;
                        if owners != expected.ownership {
                            return Err(Error::IntegrityFailed);
                        }
                        let mut actual_resources = Vec::new();
                        let mut stmt=transaction.prepare("SELECT resource_kind, resource_id, reference_json FROM data_inventory_references WHERE record_kind=?1 AND record_id=?2 ORDER BY resource_kind,resource_id LIMIT ?3")?;
                        let mut rr =
                            stmt.query(params![kind.key(), id, RECORD_RESOURCE_LIMIT + 1])?;
                        let mut count = 0;
                        while let Some(r) = rr.next()? {
                            count += 1;
                            if count > RECORD_RESOURCE_LIMIT {
                                return Err(Error::IntegrityFailed);
                            }
                            let resource: InventoryResource =
                                serde_json::from_str(&bounded_text(r, 2, 1024)?)?;
                            validate_resource(&resource)?;
                            actual_resources.push(resource.clone());
                            if bounded_text(r, 0, 64)? != resource.kind.key()
                                || bounded_text(r, 1, 256)? != resource.identity
                            {
                                return Err(Error::IntegrityFailed);
                            }
                            let entry = resources
                                .entry((resource.kind, resource.identity.clone()))
                                .or_insert_with(|| InventoryResourceSummary {
                                    resource: resource.clone(),
                                    referenced_by_projects: vec![],
                                    referenced_projects_complete: true,
                                    referenced_by_application: false,
                                    reference_count: 0,
                                    shared: false,
                                    ownership_coverage_complete: true,
                                    physical_state_verified: false,
                                });
                            if entry.resource != resource {
                                return Err(Error::IntegrityFailed);
                            }
                            entry.reference_count += 1;
                            entry.referenced_by_application |= owners.application;
                            entry.referenced_by_projects.extend(owners.projects.clone());
                            entry.referenced_by_projects.sort();
                            entry.referenced_by_projects.dedup();
                            if resources.len() > RESOURCE_LIMIT {
                                return Err(Error::InvalidInput);
                            }
                        }
                        actual_resources
                            .sort_by(|a, b| (a.kind, &a.identity).cmp(&(b.kind, &b.identity)));
                        let mut expected_resources = expected.resources;
                        expected_resources
                            .sort_by(|a, b| (a.kind, &a.identity).cmp(&(b.kind, &b.identity)));
                        if actual_resources != expected_resources {
                            return Err(Error::IntegrityFailed);
                        }
                        let included = owners.projects.iter().any(|p| p == project_id);
                        let d = if included && (owners.application || owners.projects.len() > 1) {
                            InventoryDisposition::Shared
                        } else if included {
                            InventoryDisposition::ProjectExclusive
                        } else if owners.projects.is_empty() {
                            InventoryDisposition::Application
                        } else {
                            InventoryDisposition::OtherProject
                        };
                        (d, Some(owners))
                    }
                };
                records.push(InventoryRecordSummary {
                    kind,
                    id,
                    content_hash,
                    disposition,
                    ownership,
                });
            }
        }
        let mut orphans = 0;
        let mut statement=transaction.prepare("SELECT record_kind,record_id FROM data_inventory_records ORDER BY record_kind,record_id LIMIT 4097")?;
        let mut rows = statement.query([])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            budget.check()?;
            count += 1;
            if count > RECORD_LIMIT {
                return Err(Error::InvalidInput);
            }
            if !present.contains(&(bounded_text(row, 0, 16)?, bounded_text(row, 1, 256)?)) {
                orphans += 1;
            }
        }
        drop(rows);
        drop(statement);
        let event_count = records
            .iter()
            .filter(|r| r.kind == InventoryRecordKind::Event)
            .count();
        let (auxiliary_rows, auxiliary_digest) = auxiliary(&transaction, &mut budget, event_count)?;
        let inventory_commit_records: usize =
            transaction.query_row("SELECT count(*) FROM data_inventory_commits", [], |r| {
                r.get(0)
            })?;
        if inventory_commit_records > RECORD_LIMIT {
            return Err(Error::InvalidInput);
        }
        let dangling:usize=transaction.query_row("SELECT count(*) FROM data_inventory_references r LEFT JOIN data_inventory_records i ON r.record_kind=i.record_kind AND r.record_id=i.record_id WHERE i.record_id IS NULL",[],|r|r.get(0))?;
        orphans += dangling;
        let dangling_commits: usize = transaction.query_row("SELECT count(*) FROM data_inventory_commits i LEFT JOIN commands c ON c.command_id=i.command_id WHERE c.command_id IS NULL", [], |r| r.get(0))?;
        orphans += dangling_commits;
        let unmapped = records
            .iter()
            .filter(|r| r.disposition == InventoryDisposition::Unmapped)
            .count();
        let stale = records
            .iter()
            .filter(|r| r.disposition == InventoryDisposition::Stale)
            .count();
        let resources = resources
            .into_values()
            .filter_map(|mut r| {
                if !r.referenced_by_projects.iter().any(|p| p == project_id) {
                    return None;
                }
                r.shared = r.referenced_by_application || r.referenced_by_projects.len() > 1;
                Some(r)
            })
            .collect();
        let mut result = ProjectDeletionInventory {
            version: 1,
            project_id: project_id.into(),
            records,
            resources,
            unmapped_records: unmapped,
            stale_records: stale,
            orphan_inventory_records: orphans,
            auxiliary_rows,
            auxiliary_digest,
            inventory_commit_records,
            sql_mapping_complete: unmapped == 0 && stale == 0 && orphans == 0,
            domain_coverage_complete: false,
            live_work_settled: false,
            physical_blob_inventory_complete: false,
            confirmation_available: false,
            digest: String::new(),
        };
        // Digest deliberately excludes only itself. The empty field is a fixed
        // versioned preimage convention, not a self-referential hash.
        result.digest = hex::encode(Sha256::digest(serde_json::to_vec(&result)?));
        budget.check()?;
        transaction.commit()?;
        Ok(result)
    }
}

pub(super) fn validate_commit(
    value: &CommitInventory,
    updates: &[&ProjectionUpdate],
    events: usize,
) -> Result<()> {
    let mut sink = CountWriter(0);
    serde_json::to_writer(&mut sink, value).map_err(|_| Error::InvalidInput)?;
    if value.events.len() != events
        || value.companions.len() != updates.len()
        || !updates
            .iter()
            .all(|u| value.companions.contains_key(&u.key))
    {
        return Err(Error::InvalidInput);
    }
    for a in std::iter::once(&value.primary)
        .chain(std::iter::once(&value.command))
        .chain(value.companions.values())
        .chain(value.events.iter())
    {
        validate_attribution(a)?;
    }
    Ok(())
}
fn validate_attribution(a: &InventoryAttribution) -> Result<()> {
    validate_owners(&a.ownership)?;
    if a.resources.len() > RECORD_RESOURCE_LIMIT {
        return Err(Error::InvalidInput);
    }
    let mut seen = BTreeSet::new();
    for r in &a.resources {
        validate_resource(r)?;
        if !seen.insert((r.kind, r.identity.as_str())) {
            return Err(Error::InvalidInput);
        }
    }
    Ok(())
}
fn validate_owners(a: &InventoryOwnership) -> Result<()> {
    if (!a.application && a.projects.is_empty()) || a.projects.len() > 64 {
        return Err(Error::InvalidInput);
    }
    let mut previous: Option<&str> = None;
    for p in &a.projects {
        project(p)?;
        if previous.is_some_and(|v| v >= p.as_str()) {
            return Err(Error::InvalidInput);
        }
        previous = Some(p);
    }
    Ok(())
}
fn project(value: &str) -> Result<()> {
    if value.len() != 36
        || Uuid::parse_str(value)
            .ok()
            .filter(|id| !id.is_nil() && id.to_string() == value)
            .is_none()
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn validate_resource(r: &InventoryResource) -> Result<()> {
    validate_id(&r.identity)?;
    if !r
        .identity
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    {
        return Err(Error::InvalidInput);
    }
    if r.kind == InventoryResourceKind::Blob
        && (r.identity.len() != 64
            || !r
                .identity
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || r.bytes.is_none_or(|n| n > 64 * 1024 * 1024))
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
struct CountWriter(usize);
impl Write for CountWriter {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let next = self
            .0
            .checked_add(b.len())
            .filter(|n| *n <= METADATA_BYTES)
            .ok_or_else(|| io::Error::other("inventory bound"))?;
        self.0 = next;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
// Kept only inside one read budget and its read transaction. Retaining just
// the last origin bounds decoded memory independently of history length.
struct AuthenticatedInventoryProof {
    origin: String,
    inventory: CommitInventory,
    bindings: BTreeMap<String, String>,
    projection_key: String,
    result: CommitResult,
    inventory_bytes: usize,
    bindings_bytes: usize,
}
struct ReadBudget {
    bytes: usize,
    deadline: Instant,
    byte_limit_reached: bool,
    proof_cache: Option<AuthenticatedInventoryProof>,
    #[cfg(test)]
    proof_authentications: usize,
    #[cfg(test)]
    reference_record_reads: usize,
}
impl ReadBudget {
    fn new() -> Self {
        Self {
            bytes: 0,
            deadline: Instant::now() + Duration::from_secs(5),
            byte_limit_reached: false,
            proof_cache: None,
            #[cfg(test)]
            proof_authentications: 0,
            #[cfg(test)]
            reference_record_reads: 0,
        }
    }
    fn check(&self) -> Result<()> {
        if Instant::now() >= self.deadline {
            #[cfg(any(test, feature = "fault-injection"))]
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!(
                "inventory ReadBudget expired: bytes={} byte_limit_reached={} deadline_overrun={:?}\n",
                self.bytes,
                self.byte_limit_reached,
                Instant::now().saturating_duration_since(self.deadline)
            ));
            Err(Error::InvalidInput)
        } else {
            Ok(())
        }
    }
    fn add(&mut self, n: usize) -> Result<()> {
        self.check()?;
        let next = self.bytes.checked_add(n).filter(|n| *n <= READ_BYTES);
        let Some(next) = next else {
            self.byte_limit_reached = true;
            #[cfg(any(test, feature = "fault-injection"))]
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!(
                "inventory ReadBudget bytes refused: prior_bytes={} requested_bytes={} byte_limit={}\n",
                self.bytes, n, READ_BYTES
            ));
            return Err(Error::InvalidInput);
        };
        self.bytes = next;
        Ok(())
    }
}
fn bounded_text(row: &rusqlite::Row<'_>, index: usize, limit: usize) -> rusqlite::Result<String> {
    let text = row
        .get_ref(index)?
        .as_str()
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    if text.len() > limit {
        return Err(rusqlite::Error::InvalidQuery);
    }
    crate::evidence_read_budget::charge(text.len())?;
    Ok(text.into())
}
fn record_hash(
    c: &Connection,
    kind: InventoryRecordKind,
    id: &str,
    budget: &mut ReadBudget,
) -> Result<Option<String>> {
    let sql=match kind {
        InventoryRecordKind::Projection=>"SELECT projection_key,revision,value_json FROM projections WHERE projection_key=?1",
        InventoryRecordKind::Command=>"SELECT command_id,projection_key,request_hash,result_json,projection_json,recorded_at FROM commands WHERE command_id=?1",
        InventoryRecordKind::Event=>"SELECT sequence,event_id,project_id,kind,payload_json,recorded_at,schema_version FROM events WHERE sequence=?1",
    };
    let mut stmt = c.prepare(sql)?;
    let columns = stmt.column_count();
    let mut rows = stmt.query([id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/data-inventory-record/v1\0");
    hash.update(kind.key().as_bytes());
    for i in 0..columns {
        match row.get_ref(i)? {
            rusqlite::types::ValueRef::Integer(v) => {
                budget.add(8)?;
                hash.update([0]);
                hash.update(v.to_le_bytes());
            }
            rusqlite::types::ValueRef::Text(v) => {
                budget.add(v.len())?;
                hash.update([1]);
                hash.update((v.len() as u64).to_le_bytes());
                hash.update(v);
            }
            _ => return Err(Error::IntegrityFailed),
        }
    }
    Ok(Some(hex::encode(hash.finalize())))
}
/// Derived by Store from the exact bytes/revisions it will write, never supplied
/// by the domain or recovered from mutable attribution rows.
pub(super) fn projection_bindings(
    key: &str,
    expected_revision: u64,
    value_json: &str,
    updates: &[&ProjectionUpdate],
) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    result.insert(
        key.into(),
        projection_hash(key, expected_revision + 1, value_json),
    );
    for update in updates {
        result.insert(
            update.key.clone(),
            projection_hash(
                &update.key,
                update.expected_revision + 1,
                &serde_json::to_string(&update.value)?,
            ),
        );
    }
    Ok(result)
}
fn projection_hash(key: &str, revision: u64, value_json: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/data-inventory-record/v1\0projection");
    hash.update([1]);
    hash.update((key.len() as u64).to_le_bytes());
    hash.update(key.as_bytes());
    hash.update([0]);
    hash.update((revision as i64).to_le_bytes());
    hash.update([1]);
    hash.update((value_json.len() as u64).to_le_bytes());
    hash.update(value_json.as_bytes());
    hex::encode(hash.finalize())
}
pub(super) fn invalidate(c: &Connection, key: &str) -> Result<()> {
    c.execute(
        "DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
        [key],
    )?;
    Ok(())
}
#[allow(clippy::too_many_arguments)]
pub(super) fn publish(
    c: &Connection,
    key: &str,
    command: &str,
    result: &CommitResult,
    value: &CommitInventory,
    base_request_hash: &str,
    projection_bindings: &BTreeMap<String, String>,
) -> Result<()> {
    c.execute("INSERT INTO data_inventory_commits(command_id,base_request_hash,inventory_json,projection_bindings_json)VALUES(?1,?2,?3,?4)",params![command,base_request_hash,serde_json::to_string(value)?,serde_json::to_string(projection_bindings)?])?;
    let mut budget = ReadBudget::new();
    set(
        c,
        InventoryRecordKind::Projection,
        key,
        command,
        &value.primary,
        &mut budget,
    )?;
    for (key, a) in &value.companions {
        set(
            c,
            InventoryRecordKind::Projection,
            key,
            command,
            a,
            &mut budget,
        )?;
    }
    set(
        c,
        InventoryRecordKind::Command,
        command,
        command,
        &value.command,
        &mut budget,
    )?;
    if let Some(first) = result.first_sequence {
        for (offset, a) in value.events.iter().enumerate() {
            set(
                c,
                InventoryRecordKind::Event,
                &(first + offset as u64).to_string(),
                command,
                a,
                &mut budget,
            )?;
        }
    }
    Ok(())
}
fn set(
    c: &Connection,
    kind: InventoryRecordKind,
    id: &str,
    command: &str,
    a: &InventoryAttribution,
    budget: &mut ReadBudget,
) -> Result<()> {
    let hash = record_hash(c, kind, id, budget)?.ok_or(Error::IntegrityFailed)?;
    c.execute(
        "DELETE FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",
        params![kind.key(), id],
    )?;
    c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json)VALUES(?1,?2,?3,?4,?5)",params![kind.key(),id,command,hash,serde_json::to_string(&a.ownership)?])?;
    for r in &a.resources {
        c.execute("INSERT INTO data_inventory_references(record_kind,record_id,resource_kind,resource_id,reference_json)VALUES(?1,?2,?3,?4,?5)",params![kind.key(),id,r.kind.key(),r.identity,serde_json::to_string(r)?])?;
    }
    Ok(())
}
fn auxiliary(
    c: &Connection,
    budget: &mut ReadBudget,
    event_count: usize,
) -> Result<(usize, String)> {
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/data-inventory-auxiliary/v1\0");
    let mut total = 0;
    for (tag,sql) in [
        (0u8,"SELECT s.rowid,s.project_id,s.kind,s.body,e.project_id,e.kind,e.payload_json FROM event_search s LEFT JOIN events e ON e.sequence=s.rowid ORDER BY s.rowid LIMIT 4097"),
        (1u8,"SELECT o.event_sequence,o.delivery_id,o.acknowledged_at,e.event_id FROM outbox o LEFT JOIN events e ON e.sequence=o.event_sequence ORDER BY o.event_sequence LIMIT 4097")
    ] {
        let mut stmt=c.prepare(sql)?;let columns=stmt.column_count();let mut rows=stmt.query([])?;let mut count=0;
        while let Some(row)=rows.next()? {
            budget.check()?;count+=1;if count>RECORD_LIMIT{return Err(Error::InvalidInput);}
            if tag==0 {for (a,b) in [(1,4),(2,5),(3,6)] {if row.get_ref(a)?.as_str().map_err(|_|Error::IntegrityFailed)?!=row.get_ref(b)?.as_str().map_err(|_|Error::IntegrityFailed)?{return Err(Error::IntegrityFailed);}}}
            else if row.get_ref(1)?.as_str().map_err(|_|Error::IntegrityFailed)?!=row.get_ref(3)?.as_str().map_err(|_|Error::IntegrityFailed)?{return Err(Error::IntegrityFailed);}
            hash.update([tag]);
            for i in 0..columns {match row.get_ref(i)? {
                rusqlite::types::ValueRef::Integer(v)=>{budget.add(8)?;hash.update([0]);hash.update(v.to_le_bytes());}
                rusqlite::types::ValueRef::Text(v)=>{budget.add(v.len())?;hash.update([1]);hash.update((v.len()as u64).to_le_bytes());hash.update(v);}
                rusqlite::types::ValueRef::Null if tag==1&&i==2=>hash.update([2]),
                _=>return Err(Error::IntegrityFailed),
            }}
        }
        if count!=event_count{return Err(Error::IntegrityFailed);}total+=count;
    }
    Ok((total, hex::encode(hash.finalize())))
}
// Exact event attribution on the caller's existing snapshot. No public new
// authority; the census caller precharges all reads before this validator.
pub(super) fn event_ownership_in(
    c: &Connection,
    sequence: u64,
) -> Result<Option<InventoryOwnership>> {
    if sequence == 0 || sequence > i64::MAX as u64 {
        return Err(Error::InvalidInput);
    }
    let id = sequence.to_string();
    let mut budget = ReadBudget::new();
    let Some(hash) = record_hash(c, InventoryRecordKind::Event, &id, &mut budget)? else {
        return Ok(None);
    };
    let saved = c.query_row("SELECT content_hash, ownership_json, origin_command_id FROM data_inventory_records WHERE record_kind='event' AND record_id=?1", [&id], |row| Ok((bounded_text(row, 0, 64)?, bounded_text(row, 1, 4096)?, bounded_text(row, 2, 256)?))).optional()?.ok_or(Error::IntegrityFailed)?;
    if saved.0 != hash {
        return Err(Error::IntegrityFailed);
    }
    let attribution =
        authenticated_attribution(c, InventoryRecordKind::Event, &id, &saved.2, &mut budget)?;
    if serde_json::from_str::<InventoryOwnership>(&saved.1)? != attribution.ownership {
        return Err(Error::IntegrityFailed);
    }
    budget.check()?;
    Ok(Some(attribution.ownership))
}

fn authenticated_attribution(
    c: &Connection,
    kind: InventoryRecordKind,
    id: &str,
    origin: &str,
    budget: &mut ReadBudget,
) -> Result<InventoryAttribution> {
    let proof = match budget.proof_cache.take() {
        Some(proof) if proof.origin == origin => {
            // Keep the same conservative per-use inspected-byte charges. Only
            // repeated SQL fetch/parse/canonical-hash work is avoided.
            budget.add(proof.inventory_bytes)?;
            budget.add(proof.bindings_bytes)?;
            proof
        }
        _ => authenticate_inventory_proof(c, origin, budget)?,
    };
    if kind == InventoryRecordKind::Projection
        && record_hash(c, kind, id, budget)?.as_ref() != proof.bindings.get(id)
    {
        return Err(Error::IntegrityFailed);
    }
    let a = match kind {
        InventoryRecordKind::Projection if id == proof.projection_key => {
            proof.inventory.primary.clone()
        }
        InventoryRecordKind::Projection => proof
            .inventory
            .companions
            .get(id)
            .cloned()
            .ok_or(Error::IntegrityFailed)?,
        InventoryRecordKind::Command if id == origin => proof.inventory.command.clone(),
        InventoryRecordKind::Command => return Err(Error::IntegrityFailed),
        InventoryRecordKind::Event => {
            let result = &proof.result;
            let n = id.parse::<u64>().map_err(|_| Error::IntegrityFailed)?;
            let first = result.first_sequence.ok_or(Error::IntegrityFailed)?;
            let last = result.last_sequence.ok_or(Error::IntegrityFailed)?;
            if result.duplicate
                || n < first
                || n > last
                || last - first + 1 != proof.inventory.events.len() as u64
            {
                return Err(Error::IntegrityFailed);
            }
            proof
                .inventory
                .events
                .get((n - first) as usize)
                .cloned()
                .ok_or(Error::IntegrityFailed)?
        }
    };
    validate_attribution(&a)?;
    budget.proof_cache = Some(proof);
    Ok(a)
}
fn authenticate_inventory_proof(
    c: &Connection,
    origin: &str,
    budget: &mut ReadBudget,
) -> Result<AuthenticatedInventoryProof> {
    let proof=c.query_row("SELECT i.base_request_hash,i.inventory_json,c.request_hash,c.projection_key,c.result_json,i.projection_bindings_json FROM data_inventory_commits i JOIN commands c ON c.command_id=i.command_id WHERE i.command_id=?1",[origin],|r|Ok((bounded_text(r,0,64)?,bounded_text(r,1,METADATA_BYTES)?,bounded_text(r,2,64)?,bounded_text(r,3,256)?,bounded_text(r,4,1024)?,bounded_text(r,5,BINDINGS_BYTES)?))).optional()?.ok_or(Error::IntegrityFailed)?;
    budget.add(proof.1.len())?;
    budget.add(proof.5.len())?;
    #[cfg(test)]
    {
        budget.proof_authentications += 1;
    }
    let inventory: CommitInventory = serde_json::from_str(&proof.1)?;
    let bindings: BTreeMap<String, String> = serde_json::from_str(&proof.5)?;
    if bindings.len() != inventory.companions.len() + 1
        || !bindings.contains_key(&proof.3)
        || inventory
            .companions
            .keys()
            .any(|key| !bindings.contains_key(key))
    {
        return Err(Error::IntegrityFailed);
    }
    let value = canonical_value(&serde_json::to_value((
        "inventoriedCommitV1",
        &proof.0,
        &inventory,
        &bindings,
    ))?);
    if hex::encode(Sha256::digest(serde_json::to_vec(&value)?)) != proof.2 {
        return Err(Error::IntegrityFailed);
    }
    Ok(AuthenticatedInventoryProof {
        origin: origin.into(),
        inventory,
        bindings,
        projection_key: proof.3,
        result: serde_json::from_str(&proof.4)?,
        inventory_bytes: proof.1.len(),
        bindings_bytes: proof.5.len(),
    })
}

#[cfg(test)]
#[path = "inventory_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "inventory_latest_tests.rs"]
mod latest_tests;

#[path = "inventory_scan.rs"]
mod scan;
pub use scan::{
    InventoryPage, InventoryResourceReference, InventoryScan, InventoryScanPhase,
    InventoryScanTotals,
};

#[path = "inventory_original_companion.rs"]
mod original_companion;
pub use original_companion::AuthenticatedOriginalCompanion;

#[path = "inventory_anchored.rs"]
mod anchored;
pub(crate) use anchored::validate_anchored_projection_in;
pub use anchored::AuthenticatedAnchoredProjection;

#[path = "inventory_direct_chat_keys.rs"]
mod direct_chat_keys;
pub(crate) use direct_chat_keys::validate_direct_chat_writer_keys_in;
pub use direct_chat_keys::{
    CapturedNativeCommand, CapturedNativeEvent, DirectChatWriterEvidence,
    DirectChatWriterKeyObservation, NativeCommandEvidence, NativeLatestEvidence,
    ScmOperationEvidence, ScmOperationKeyObservation,
};

#[path = "inventory_census_relations.rs"]
pub(crate) mod census_relations;
