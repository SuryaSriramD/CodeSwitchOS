//! Encrypted, transactionally replayable app state. Provider credentials never belong here.

mod backup;
mod backup_codec;
mod blobs;
mod command_ids;
mod dispatch_gate;
mod event_pages;
mod event_scope_search;
pub mod experiment_key;
mod inventory;
mod keychain;
mod latest_command;
mod native_process_search;
pub mod ordinary_archive;
mod projection_keys;
mod recovery_key;
mod redaction;
mod request_claims;
pub use recovery_key::{unwrap_recovery_key, wrap_recovery_key};

pub use backup::{
    active_store_path, inspect_backup, inspect_backup_attempt, open_with_upgrade_backup,
    open_with_upgrade_backup_observed, restore_backup_to_new, ActiveStore, BackupAttempt,
    BackupDestination, BackupError, BackupLimits, BackupOptions, BackupResult, BackupStop,
    BackupSummary, InspectedBackup, ManagedRootCoverage, ManagedRootKind, OfflineBackupAccess,
    OfflineBackupSource, RestoredArtifactLocation, RestoredBackup, RestoredCopyLocation,
    RestoredDirectoryCursor, RestoredDirectoryEntry, RestoredDirectoryPage, RestoredEntryKind,
    RestoredGeneration, RestoredRootMapping, UpgradeBackup, UpgradeStage,
};
pub use blobs::{BlobRef, BlobStore};
pub use command_ids::{CommandIdEntry, CommandIdPage};
pub use dispatch_gate::{DispatchGuard, WorkspaceLifecycleGuard};
pub use event_pages::ProjectEventPage;
pub use event_scope_search::EventSearchScope;
pub use inventory::{
    AuthenticatedCommandProjection, AuthenticatedLatestProjection, CommitInventory,
    InventoryAttribution, InventoryDisposition, InventoryOwnership, InventoryPage,
    InventoryRecordKind, InventoryRecordSummary, InventoryResource, InventoryResourceKind,
    InventoryResourceReference, InventoryResourceSummary, InventoryScan, InventoryScanPhase,
    InventoryScanTotals, ProjectDeletionInventory,
};
pub use keychain::{app_key, install_recovered_app_key};
pub use native_process_search::{NativeProcessEventRole, NativeProcessEventSearchScope};
pub use projection_keys::ProjectionKeyPage;
pub use redaction::{redact_text, redact_value, screen_bytes};
pub use request_claims::{
    FreshRequestClaim, RequestClaimCommit, RequestClaimInspection, RequestClaimSpec,
};

#[cfg(feature = "fault-injection")]
pub use observation::CommitBoundary;

mod observation {
    /// Stop points for a process-kill harness. Production callers use `Store::commit`.
    #[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "snake_case")]
    pub enum CommitBoundary {
        TransactionOpened,
        EventStaged,
        EventsStaged,
        ProjectionStaged,
        BeforeCommit,
        Committed,
    }
}

use chrono::Utc;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    sync::{Mutex, MutexGuard},
    time::Duration,
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub type Result<T> = std::result::Result<T, Error>;
const SCHEMA_VERSION: i64 = 6;
/// Schema understood by this binary; this does not inspect any open store.
pub const fn supported_schema_version() -> i64 {
    SCHEMA_VERSION
}
const MAX_PAGE_SIZE: usize = 1_000;
const MAX_COMMIT_BYTES: usize = 8 * 1024 * 1024;
const MAX_DEPENDENT_PROJECTIONS: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("encrypted database operation failed: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("storage I/O operation failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON data: {0}")]
    Json(#[from] serde_json::Error),
    #[error("SQLCipher is required; plaintext storage is unavailable")]
    EncryptionUnavailable,
    #[error("database could not be unlocked or is damaged")]
    UnlockFailed,
    #[error("database schema {found} is unsupported (supported: {supported})")]
    UnsupportedSchema { found: i64, supported: i64 },
    #[error("projection revision conflict: expected {expected}, actual {actual}")]
    RevisionConflict { expected: u64, actual: u64 },
    #[error("dependent projection {key} changed: expected {expected}, actual {actual}")]
    GuardConflict {
        key: String,
        expected: u64,
        actual: u64,
    },
    #[error("command ID was already used for a different request")]
    IdempotencyConflict,
    #[error("invalid or oversized storage input")]
    InvalidInput,
    #[error("known sensitive data detected; redact before persistence")]
    SensitiveData,
    #[error("storage connection lock is poisoned")]
    LockPoisoned,
    #[error("database dispatch gate is busy or was acquired recursively")]
    DispatchBusy,
    #[error("dispatch guard belongs to another Store instance")]
    DispatchGuardMismatch,
    #[error("database dispatch gate path, ownership or physical identity changed")]
    DispatchIdentityChanged,
    #[error("storage integrity check failed")]
    IntegrityFailed,
    #[error("ordinary-request archive has not completed its authenticated cutover")]
    RequestClaimArchiveUnavailable,
    #[error("destination already exists; replacement requires a separate recovery decision")]
    DestinationExists,
    #[error("blob authentication failed or content does not match its reference")]
    BlobAuthenticationFailed,
    #[error("application encryption key is missing; restore the key instead of replacing it")]
    KeyMissing,
    #[error("application encryption key has an invalid length")]
    InvalidKey,
    #[error("Keychain operation failed (OS status {0})")]
    Keychain(i32),
    #[error("the platform does not provide the required macOS Keychain")]
    KeychainUnavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Projection {
    pub revision: u64,
    pub value: Value,
}

/// A dependency checked inside the same write transaction as the new projection.
/// This proves a recorded revision stayed current, not that its contents grant permission.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectionGuard {
    pub key: String,
    pub expected_revision: u64,
}

/// A companion projection replaced atomically with a primary command's state and events.
/// Each successful fresh command advances this projection from `expected_revision` by one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectionUpdate {
    pub key: String,
    pub expected_revision: u64,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NewEvent {
    pub project_id: String,
    pub kind: String,
    pub payload: Value,
}

impl NewEvent {
    pub fn new(project_id: impl Into<String>, kind: impl Into<String>, payload: Value) -> Self {
        Self {
            project_id: project_id.into(),
            kind: kind.into(),
            payload,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventRecord {
    pub sequence: u64,
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub payload: Value,
    pub recorded_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommitResult {
    pub revision: u64,
    pub first_sequence: Option<u64>,
    pub last_sequence: Option<u64>,
    pub duplicate: bool,
}

/// Original committed facts for one command. Historical evidence only; these
/// records never recreate a dispatch permit or establish current authority.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandEvidence {
    pub projection: Value,
    pub result: CommitResult,
    pub events: Vec<EventRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OutboxRecord {
    /// Stable delivery ID. Consumers deduplicate by this value.
    pub id: String,
    pub event: EventRecord,
}

/// One serialized connection, with SQLite transactions providing cross-connection exclusion.
/// No `Debug` implementation: connection configuration and key material must stay private.
pub struct Store {
    connection: Mutex<Connection>,
    key: Zeroizing<[u8; 32]>,
    dispatch_gate: dispatch_gate::DispatchGate,
}

impl Store {
    /// Nonblocking operation-owner exclusion across Store instances/processes.
    /// No SQLite transaction or dispatch gate is held while the returned guard
    /// lives. Acquiring this is not evidence that external effects are settled.
    pub fn workspace_lifecycle_guard(
        &self,
        operation_id: &str,
    ) -> Result<WorkspaceLifecycleGuard<'_>> {
        self.dispatch_gate.acquire_workspace_lifecycle(operation_id)
    }

    pub fn open(path: impl AsRef<Path>, key: &[u8; 32]) -> Result<Self> {
        let path = path.as_ref();
        ensure_parent(path)?;
        let dispatch_gate = dispatch_gate::DispatchGate::open(path)?;
        let guard = dispatch_gate.acquire()?;
        let mut connection = open_keyed(path, key, false)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.pragma_update(None, "temp_store", "MEMORY")?;
        // SQLCipher encrypts database and WAL pages. No plaintext header is enabled.
        let journal_mode: String =
            connection.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            return Err(Error::EncryptionUnavailable);
        }
        migrate(&mut connection)?;
        dispatch_gate.validate(&guard)?;
        drop(guard);
        Ok(Self {
            connection: Mutex::new(connection),
            key: Zeroizing::new(*key),
            dispatch_gate,
        })
    }

    /// Serialize a short dispatch claim/submission with ALL cooperating Store
    /// mutations for this database. Acquire before final authority reads, commit
    /// using a matching `*_with_dispatch` variant, submit, then drop the guard.
    /// Never wait for model output or call a normal mutation while holding it.
    /// Acquisition has a five-second timeout; reads require no dispatch guard.
    pub fn dispatch_guard(&self) -> Result<DispatchGuard<'_>> {
        self.dispatch_gate.acquire()
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>> {
        self.connection.lock().map_err(|_| Error::LockPoisoned)
    }

    pub fn load_projection(&self, key: &str) -> Result<Option<Projection>> {
        validate_id(key)?;
        let connection = self.lock()?;
        let row: Option<(u64, String)> = connection
            .query_row(
                "SELECT revision, value_json FROM projections WHERE projection_key = ?1",
                [key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(revision, json)| {
            Ok(Projection {
                revision,
                value: serde_json::from_str(&json)?,
            })
        })
        .transpose()
    }

    /// Return the original response before generating new UUIDs/timestamps for a retried command.
    /// The caller must compare its own stable input digest stored in that response.
    pub fn load_command_projection(&self, key: &str, command_id: &str) -> Result<Option<Value>> {
        validate_id(key)?;
        validate_id(command_id)?;
        let connection = self.lock()?;
        let row: Option<(String, String)> = connection
            .query_row(
                "SELECT projection_key, projection_json FROM commands WHERE command_id = ?1",
                [command_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            None => Ok(None),
            Some((stored_key, _)) if stored_key != key => Err(Error::IdempotencyConflict),
            Some((_, json)) => Ok(Some(serde_json::from_str(&json)?)),
        }
    }

    /// Read the original projection and its exact global event range in one
    /// snapshot. Never substitute later events, filter away missing rows, or
    /// return a truncated range as complete evidence.
    pub fn load_command_evidence(
        &self,
        key: &str,
        command_id: &str,
    ) -> Result<Option<CommandEvidence>> {
        validate_id(key)?;
        validate_id(command_id)?;
        let mut connection = self.lock()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let row: Option<(String, String, String)> = transaction
            .query_row(
                "SELECT projection_key, projection_json, result_json FROM commands WHERE command_id = ?1",
                [command_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((stored_key, projection, result)) = row else {
            return Ok(None);
        };
        if stored_key != key {
            return Err(Error::IdempotencyConflict);
        }
        let result: CommitResult = serde_json::from_str(&result)?;
        if result.revision == 0 || result.revision > i64::MAX as u64 || result.duplicate {
            return Err(Error::IntegrityFailed);
        }
        let events = match (result.first_sequence, result.last_sequence) {
            (None, None) => Vec::new(),
            (Some(first), Some(last))
                if first > 0
                    && last >= first
                    && last <= i64::MAX as u64
                    && last - first < MAX_PAGE_SIZE as u64 =>
            {
                let mut statement = transaction.prepare(
                    "SELECT sequence, event_id, project_id, kind, payload_json, recorded_at FROM events WHERE sequence BETWEEN ?1 AND ?2 ORDER BY sequence",
                )?;
                let events = statement
                    .query_map(params![first, last], event_row)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                if events.len() as u64 != last - first + 1
                    || events
                        .iter()
                        .enumerate()
                        .any(|(index, event)| event.sequence != first + index as u64)
                {
                    return Err(Error::IntegrityFailed);
                }
                events
            }
            _ => return Err(Error::IntegrityFailed),
        };
        let evidence = CommandEvidence {
            projection: serde_json::from_str(&projection)?,
            result,
            events,
        };
        transaction.commit()?;
        Ok(Some(evidence))
    }

    /// Persist projection, immutable events, notification outbox, and response in one FULL-sync commit.
    /// An absent projection has revision zero. No acknowledgment is returned before commit succeeds.
    pub fn commit(
        &self,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
    ) -> Result<CommitResult> {
        self.commit_observed(
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            &[],
            &[],
            |_| Ok(()),
        )
    }

    /// Commit only while every dependency revision is current. An absent projection
    /// has revision zero. Guards also apply to duplicate receipts, so a stale caller
    /// cannot use a historical receipt as proof of current dependency eligibility.
    /// Guard order is immaterial; duplicate keys and self-guards are rejected.
    pub fn commit_guarded(
        &self,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
        guards: &[ProjectionGuard],
    ) -> Result<CommitResult> {
        self.commit_observed(
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            &[],
            guards,
            |_| Ok(()),
        )
    }

    /// Atomically replace the primary projection and its companions, including events,
    /// search, outbox and the original primary response. Missing projections have revision
    /// zero. A fresh command checks all expected revisions before staging any writes.
    ///
    /// Updates and guards have a combined limit of 64 and cannot overlap each other or
    /// the primary key. Their order is immaterial. Identical retries check current guards
    /// and return the original primary receipt without rewriting any projection; current
    /// companion revisions do not invalidate that historical receipt. Callers must never
    /// treat a duplicate receipt as permission to repeat external effects.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_with_updates(
        &self,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
    ) -> Result<CommitResult> {
        self.commit_observed(
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            updates,
            guards,
            |_| Ok(()),
        )
    }

    /// Harness-only instrumentation, including callbacks while a write transaction is open.
    /// A callback error at `Committed` occurs after durable commit; never use this API for dispatch.
    #[cfg(feature = "fault-injection")]
    pub fn commit_with_observer(
        &self,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
        observer: impl FnMut(CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        self.commit_observed(
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            &[],
            &[],
            observer,
        )
    }

    /// Harness-only companion-commit instrumentation. `ProjectionStaged` is emitted for
    /// the primary and then each companion in key order. Errors before `Committed` roll
    /// back the entire command; an error at `Committed` is after the durable commit.
    #[cfg(feature = "fault-injection")]
    #[allow(clippy::too_many_arguments)]
    pub fn commit_with_updates_and_observer(
        &self,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        observer: impl FnMut(CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        self.commit_observed(
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            updates,
            guards,
            observer,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_observed(
        &self,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        let dispatch = self.dispatch_guard()?;
        self.commit_observed_with_dispatch(
            &dispatch,
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            updates,
            guards,
            observer,
        )
    }

    /// Commit a projection while retaining this Store's dispatch gate across the
    /// later short transport submission. The SQLite transaction ends on return.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_guarded_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
        guards: &[ProjectionGuard],
    ) -> Result<CommitResult> {
        self.commit_observed_with_dispatch(
            dispatch,
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            &[],
            guards,
            |_| Ok(()),
        )
    }

    /// Companion-update variant for a caller already holding this Store's gate.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_with_updates_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
    ) -> Result<CommitResult> {
        self.commit_observed_with_dispatch(
            dispatch,
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            updates,
            guards,
            |_| Ok(()),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_observed_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        self.commit_observed_with_inventory(
            dispatch,
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            updates,
            guards,
            None,
            observer,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_observed_with_inventory(
        &self,
        dispatch: &DispatchGuard<'_>,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        inventory: Option<&CommitInventory>,
        observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        self.commit_observed_with_inventory_and_claim(
            dispatch,
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            updates,
            guards,
            inventory,
            None,
            observer,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_observed_with_inventory_and_claim(
        &self,
        dispatch: &DispatchGuard<'_>,
        key: &str,
        expected_revision: u64,
        command_id: &str,
        new_projection: &Value,
        new_events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        inventory: Option<&CommitInventory>,
        claim: Option<&request_claims::PreparedRequestClaim>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        self.dispatch_gate.validate(dispatch)?;
        validate_id(key)?;
        validate_id(command_id)?;
        if expected_revision >= i64::MAX as u64
            || new_events.len() > MAX_PAGE_SIZE
            || updates.len() > MAX_DEPENDENT_PROJECTIONS
            || guards.len() > MAX_DEPENDENT_PROJECTIONS - updates.len()
        {
            return Err(Error::InvalidInput);
        }
        let mut updates: Vec<_> = updates.iter().collect();
        updates.sort_by(|a, b| a.key.cmp(&b.key));
        for (index, update) in updates.iter().enumerate() {
            validate_id(&update.key)?;
            if update.key == key
                || update.expected_revision >= i64::MAX as u64
                || (index > 0 && updates[index - 1].key == update.key)
            {
                return Err(Error::InvalidInput);
            }
        }
        let mut guards = guards.to_vec();
        guards.sort_by(|a, b| a.key.cmp(&b.key));
        for (index, guard) in guards.iter().enumerate() {
            validate_id(&guard.key)?;
            if guard.key == key
                || guard.expected_revision > i64::MAX as u64
                || (index > 0 && guards[index - 1].key == guard.key)
                || updates
                    .binary_search_by(|update| update.key.cmp(&guard.key))
                    .is_ok()
            {
                return Err(Error::InvalidInput);
            }
        }
        for event in new_events {
            validate_id(&event.project_id)?;
            validate_id(&event.kind)?;
        }
        if let Some(inventory) = inventory {
            inventory::validate_commit(inventory, &updates, new_events.len())?;
        }
        let projection_json = serde_json::to_string(new_projection)?;
        // Preserve both existing commit and commit_guarded fingerprints when updates are absent.
        let request_value = canonical_value(&if !updates.is_empty() {
            serde_json::to_value((
                "companionCommitV1",
                key,
                expected_revision,
                new_projection,
                new_events,
                &updates,
                &guards,
            ))?
        } else if guards.is_empty() {
            serde_json::to_value((key, expected_revision, new_projection, new_events))?
        } else {
            serde_json::to_value((
                "guardedCommitV1",
                key,
                expected_revision,
                new_projection,
                new_events,
                &guards,
            ))?
        });
        let base_request_bytes = Zeroizing::new(serde_json::to_vec(&request_value)?);
        if base_request_bytes.len() > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        let base_request_hash = hex::encode(Sha256::digest(base_request_bytes.as_slice()));
        let projection_bindings = inventory
            .map(|_| {
                inventory::projection_bindings(key, expected_revision, &projection_json, &updates)
            })
            .transpose()?;
        let request_value = if let Some(inventory) = inventory {
            canonical_value(&serde_json::to_value((
                "inventoriedCommitV1",
                &base_request_hash,
                inventory,
                projection_bindings.as_ref().ok_or(Error::IntegrityFailed)?,
            ))?)
        } else {
            request_value
        };
        let request = Zeroizing::new(serde_json::to_vec(&request_value)?);
        if request.len() > MAX_COMMIT_BYTES
            || (inventory.is_some()
                && base_request_bytes
                    .len()
                    .checked_add(request.len())
                    .is_none_or(|bytes| bytes > MAX_COMMIT_BYTES))
        {
            return Err(Error::InvalidInput);
        }
        if let Some(claim) = claim {
            let ordinary_bytes = request.len()
                + if inventory.is_some() {
                    base_request_bytes.len()
                } else {
                    0
                };
            if ordinary_bytes
                .checked_add(claim.additional_commit_bytes()?)
                .is_none_or(|bytes| bytes > MAX_COMMIT_BYTES)
            {
                return Err(Error::InvalidInput);
            }
        }
        if redact_value(new_projection) != *new_projection
            || updates
                .iter()
                .any(|update| redact_value(&update.value) != update.value)
            || new_events
                .iter()
                .any(|event| redact_value(&event.payload) != event.payload)
            || redaction::contains_sensitive(
                std::str::from_utf8(&request).map_err(|_| Error::InvalidInput)?,
            )
            || redaction::contains_sensitive(
                std::str::from_utf8(&base_request_bytes).map_err(|_| Error::InvalidInput)?,
            )
        {
            return Err(Error::SensitiveData);
        }
        let fingerprint = hex::encode(Sha256::digest(request.as_slice()));
        let mut connection = self.lock()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        if let Some(claim) = claim {
            claim.validate(&transaction, &self.key)?;
        }
        for guard in &guards {
            let actual: u64 = transaction
                .query_row(
                    "SELECT revision FROM projections WHERE projection_key = ?1",
                    [&guard.key],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            if actual != guard.expected_revision {
                return Err(Error::GuardConflict {
                    key: guard.key.clone(),
                    expected: guard.expected_revision,
                    actual,
                });
            }
        }
        let previous: Option<(String, String)> = transaction
            .query_row(
                "SELECT request_hash, result_json FROM commands WHERE command_id = ?1",
                [command_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((stored_hash, result_json)) = previous {
            if stored_hash != fingerprint {
                return Err(Error::IdempotencyConflict);
            }
            let mut result: CommitResult = serde_json::from_str(&result_json)?;
            result.duplicate = true;
            return Ok(result);
        }
        let actual: u64 = transaction
            .query_row(
                "SELECT revision FROM projections WHERE projection_key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        if actual != expected_revision {
            return Err(Error::RevisionConflict {
                expected: expected_revision,
                actual,
            });
        }
        // Validate every companion before the first event or projection is written.
        // Duplicate commands returned above intentionally do not compare these historical
        // revisions or replay their writes.
        for update in &updates {
            let actual: u64 = transaction
                .query_row(
                    "SELECT revision FROM projections WHERE projection_key = ?1",
                    [&update.key],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            if actual != update.expected_revision {
                return Err(Error::GuardConflict {
                    key: update.key.clone(),
                    expected: update.expected_revision,
                    actual,
                });
            }
        }
        let revision = actual + 1;
        let now = Utc::now().to_rfc3339();
        let mut first_sequence = None;
        let mut last_sequence = None;
        for event in new_events {
            let id = Uuid::new_v4().to_string();
            let json = serde_json::to_string(&event.payload)?;
            transaction.execute(
                "INSERT INTO events(event_id, project_id, kind, payload_json, recorded_at, schema_version) VALUES (?1, ?2, ?3, ?4, ?5, 1)",
                params![id, event.project_id, event.kind, json, now],
            )?;
            let sequence = transaction.last_insert_rowid() as u64;
            observer(observation::CommitBoundary::EventStaged)?;
            first_sequence.get_or_insert(sequence);
            last_sequence = Some(sequence);
            transaction.execute(
                "INSERT INTO event_search(rowid, project_id, kind, body) VALUES (?1, ?2, ?3, ?4)",
                params![sequence, event.project_id, event.kind, json],
            )?;
            transaction.execute(
                "INSERT INTO outbox(delivery_id, event_sequence) VALUES (?1, ?2)",
                params![id, sequence],
            )?;
        }
        observer(observation::CommitBoundary::EventsStaged)?;
        transaction.execute(
            "INSERT INTO projections(projection_key, revision, value_json) VALUES (?1, ?2, ?3) ON CONFLICT(projection_key) DO UPDATE SET revision=excluded.revision, value_json=excluded.value_json",
            params![key, revision, projection_json],
        )?;
        observer(observation::CommitBoundary::ProjectionStaged)?;
        for update in &updates {
            transaction.execute(
                "INSERT INTO projections(projection_key, revision, value_json) VALUES (?1, ?2, ?3) ON CONFLICT(projection_key) DO UPDATE SET revision=excluded.revision, value_json=excluded.value_json",
                params![update.key, update.expected_revision + 1, serde_json::to_string(&update.value)?],
            )?;
            observer(observation::CommitBoundary::ProjectionStaged)?;
        }
        let result = CommitResult {
            revision,
            first_sequence,
            last_sequence,
            duplicate: false,
        };
        transaction.execute(
            "INSERT INTO commands(command_id, projection_key, request_hash, result_json, projection_json, recorded_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![command_id, key, fingerprint, serde_json::to_string(&result)?, projection_json, now],
        )?;
        if let Some(inventory) = inventory {
            inventory::publish(
                &transaction,
                key,
                command_id,
                &result,
                inventory,
                &base_request_hash,
                projection_bindings.as_ref().ok_or(Error::IntegrityFailed)?,
            )?;
        } else {
            // An unclassified overwrite cannot inherit an older mapping.
            inventory::invalidate(&transaction, key)?;
            for update in &updates {
                inventory::invalidate(&transaction, &update.key)?;
            }
        }
        if let Some(claim) = claim {
            claim.publish(&transaction, &result)?;
        }
        observer(observation::CommitBoundary::BeforeCommit)?;
        transaction.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(result)
    }

    /// Replay committed events for exactly one project. Sequence is globally ordered, so gaps are normal.
    pub fn replay(
        &self,
        project_id: &str,
        after_sequence: u64,
        limit: usize,
    ) -> Result<Vec<EventRecord>> {
        validate_id(project_id)?;
        if after_sequence > i64::MAX as u64 {
            return Err(Error::InvalidInput);
        }
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT sequence, event_id, project_id, kind, payload_json, recorded_at FROM events WHERE project_id = ?1 AND sequence > ?2 ORDER BY sequence LIMIT ?3",
        )?;
        let records = statement.query_map(
            params![project_id, after_sequence, limit.min(MAX_PAGE_SIZE)],
            event_row,
        )?;
        records
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Error::from)
    }

    /// Literal all-term search. Project scoping is mandatory; FTS operators are not interpreted.
    pub fn search(&self, project_id: &str, query: &str, limit: usize) -> Result<Vec<EventRecord>> {
        self.search_filtered(project_id, query, limit, None)
    }

    /// Search one event schema within a project, applying the kind filter before the limit.
    pub fn search_kind(
        &self,
        project_id: &str,
        kind: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<EventRecord>> {
        validate_id(kind)?;
        self.search_filtered(project_id, query, limit, Some(kind))
    }

    fn search_filtered(
        &self,
        project_id: &str,
        query: &str,
        limit: usize,
        kind: Option<&str>,
    ) -> Result<Vec<EventRecord>> {
        validate_id(project_id)?;
        if query.len() > 4096 {
            return Err(Error::InvalidInput);
        }
        let literal_query = query
            .split_whitespace()
            .map(|word| format!("\"{}\"", word.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND ");
        if literal_query.is_empty() {
            return Ok(Vec::new());
        }
        let connection = self.lock()?;
        // Rank only identities before loading complete payloads. Carrying payloads
        // through the top-N sorter makes common terms expensive on long histories.
        // Both scope filters precede LIMIT; the outer order preserves rank and ties.
        let mut statement = connection.prepare(
            "WITH ranked AS MATERIALIZED (
                SELECT e.sequence, bm25(event_search) AS score
                FROM event_search JOIN events e ON e.sequence = event_search.rowid
                WHERE event_search MATCH ?1 AND e.project_id = ?2
                    AND (?3 IS NULL OR e.kind = ?3)
                ORDER BY score, e.sequence DESC LIMIT ?4
            )
            SELECT e.sequence, e.event_id, e.project_id, e.kind, e.payload_json, e.recorded_at
            FROM ranked JOIN events e ON e.sequence = ranked.sequence
            ORDER BY ranked.score, e.sequence DESC",
        )?;
        let records = statement.query_map(
            params![literal_query, project_id, kind, limit.min(MAX_PAGE_SIZE)],
            event_row,
        )?;
        records
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Error::from)
    }

    /// Durable notification queue. Delivery is at least once; acknowledgment is explicit.
    pub fn pending_outbox(&self, limit: usize) -> Result<Vec<OutboxRecord>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT e.sequence, e.event_id, e.project_id, e.kind, e.payload_json, e.recorded_at, o.delivery_id FROM outbox o JOIN events e ON e.sequence=o.event_sequence WHERE o.acknowledged_at IS NULL ORDER BY e.sequence LIMIT ?1",
        )?;
        let records = statement.query_map([limit.min(MAX_PAGE_SIZE)], |row| {
            Ok(OutboxRecord {
                id: row.get(6)?,
                event: event_row(row)?,
            })
        })?;
        records
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Error::from)
    }

    pub fn acknowledge_outbox(&self, delivery_id: &str) -> Result<bool> {
        validate_id(delivery_id)?;
        let _dispatch = self.dispatch_guard()?;
        let connection = self.lock()?;
        Ok(connection.execute("UPDATE outbox SET acknowledged_at = ?2 WHERE delivery_id = ?1 AND acknowledged_at IS NULL", params![delivery_id, Utc::now().to_rfc3339()])? > 0)
    }

    pub fn integrity_check(&self) -> Result<()> {
        let connection = self.lock()?;
        check_integrity(&connection)
    }

    /// Consistent encrypted database snapshot. Uses the same key/settings; never copies a live WAL file.
    /// Blobs and app workspaces are separate artifacts and are not included by this API.
    pub fn backup_to(&self, destination: impl AsRef<Path>) -> Result<()> {
        let connection = self.lock()?;
        backup_connection(&connection, destination.as_ref(), &self.key)
    }

    /// Restore to a new path, preserving the source. Existing targets are never overwritten.
    pub fn restore_from(
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
        key: &[u8; 32],
    ) -> Result<Self> {
        let source = open_keyed(source.as_ref(), key, true)?;
        verify_schema(&source)?;
        check_integrity(&source)?;
        backup_connection(&source, destination.as_ref(), key)?;
        Self::open(destination, key)
    }
}

fn event_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<EventRecord> {
    let json: String = row.get(4)?;
    let payload = serde_json::from_str(&json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(EventRecord {
        sequence: row.get(0)?,
        id: row.get(1)?,
        project_id: row.get(2)?,
        kind: row.get(3)?,
        payload,
        recorded_at: row.get(5)?,
    })
}

fn open_keyed(path: &Path, key: &[u8; 32], read_only: bool) -> Result<Connection> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(Error::InvalidInput);
        }
    }
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    };
    // macOS exposes /var and /tmp through system symlinks. Resolve the parent once,
    // retaining NOFOLLOW on the actual database leaf to avoid credential-store redirection.
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let resolved = fs::canonicalize(parent)?.join(path.file_name().ok_or(Error::InvalidInput)?);
    let connection = Connection::open_with_flags(
        &resolved,
        flags | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    configure_keyed(&connection, key)?;
    if !read_only {
        private_file(&resolved)?;
    }
    Ok(connection)
}

// Shared key setup only: no schema migration or persistent journal-mode change.
fn configure_keyed(connection: &Connection, key: &[u8; 32]) -> Result<()> {
    // Raw SQLCipher key syntax, not a passphrase. Temporary encoding is wiped on drop.
    let mut encoded = Zeroizing::new([0u8; 67]);
    encoded[..2].copy_from_slice(b"x'");
    hex::encode_to_slice(key, &mut encoded[2..66]).map_err(|_| Error::InvalidKey)?;
    encoded[66] = b'\'';
    let key_literal = std::str::from_utf8(encoded.as_ref()).map_err(|_| Error::InvalidKey)?;
    connection
        .pragma_update(None, "key", key_literal)
        .map_err(|_| Error::UnlockFailed)?;
    let version: String = connection
        .query_row("PRAGMA cipher_version", [], |row| row.get(0))
        .map_err(|_| Error::EncryptionUnavailable)?;
    if version.is_empty() {
        return Err(Error::EncryptionUnavailable);
    }
    connection.pragma_update(None, "cipher_compatibility", 4)?;
    connection.pragma_update(None, "cipher_memory_security", "ON")?;
    connection
        .query_row("SELECT count(*) FROM sqlite_master", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(|_| Error::UnlockFailed)?;
    Ok(())
}

fn migrate(connection: &mut Connection) -> Result<()> {
    let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if !(0..=SCHEMA_VERSION).contains(&version) {
        return Err(Error::UnsupportedSchema {
            found: version,
            supported: SCHEMA_VERSION,
        });
    }
    if version == SCHEMA_VERSION {
        return verify_schema(connection);
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Re-read inside the write transaction so concurrent first-open attempts cannot race migration.
    let locked_version: i64 = transaction.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if !(0..=SCHEMA_VERSION).contains(&locked_version) {
        return Err(Error::UnsupportedSchema {
            found: locked_version,
            supported: SCHEMA_VERSION,
        });
    }
    if locked_version == 0 {
        transaction.execute_batch(include_str!("schema.sql"))?;
    }
    if locked_version < 2 {
        transaction.execute_batch(include_str!("schema_v2.sql"))?;
    }
    if locked_version < 3 {
        transaction.execute_batch(include_str!("schema_v3.sql"))?;
    }
    if locked_version < 4 {
        transaction.execute_batch(include_str!("schema_v4.sql"))?;
    }
    if locked_version < 5 {
        transaction.execute_batch(include_str!("schema_v5.sql"))?;
    }
    if locked_version < 6 {
        transaction.execute_batch(include_str!("schema_v6.sql"))?;
    }
    transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    verify_schema(&transaction)?;
    transaction.commit()?;
    Ok(())
}

fn verify_schema(connection: &Connection) -> Result<()> {
    let found: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if !(1..=SCHEMA_VERSION).contains(&found) {
        return Err(Error::UnsupportedSchema {
            found,
            supported: SCHEMA_VERSION,
        });
    }
    // Validate the supported base layout without changing the source backup.
    // Migration (including its new index) occurs only after a new destination is copied.
    for query in [
        "SELECT projection_key, revision, value_json FROM projections LIMIT 0",
        "SELECT command_id, projection_key, request_hash, result_json, projection_json, recorded_at FROM commands LIMIT 0",
        "SELECT sequence, event_id, project_id, kind, payload_json, recorded_at, schema_version FROM events LIMIT 0",
        "SELECT delivery_id, event_sequence, acknowledged_at FROM outbox LIMIT 0",
        "SELECT project_id, kind, body FROM event_search LIMIT 0",
    ] {
        connection.prepare(query)?;
    }
    if found >= 3 {
        connection.prepare("SELECT record_kind,record_id,origin_command_id,content_hash,ownership_json FROM data_inventory_records LIMIT 0")?;
        connection.prepare("SELECT record_kind,record_id,resource_kind,resource_id,reference_json FROM data_inventory_references LIMIT 0")?;
        connection.prepare("SELECT command_id,base_request_hash,inventory_json,projection_bindings_json FROM data_inventory_commits LIMIT 0")?;
    }
    if found >= 4 {
        let journal_version: Option<i64> = connection
            .query_row(
                "SELECT version FROM storage_format_versions WHERE format = 'direct_chat_journal'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if journal_version != Some(2) {
            return Err(Error::IntegrityFailed);
        }
    }
    if found >= 5 {
        for format in [
            "conversation_admission",
            "compact_activity_receipts",
            "canonical_chat_evidence",
            "project_lifecycle",
        ] {
            let version: Option<i64> = connection
                .query_row(
                    "SELECT version FROM storage_format_versions WHERE format = ?1",
                    [format],
                    |row| row.get(0),
                )
                .optional()?;
            if version != Some(1) {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    if found >= 6 {
        request_claims::verify_schema(connection)?;
    }
    Ok(())
}

fn check_integrity(connection: &Connection) -> Result<()> {
    let result: String = connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if result != "ok" {
        return Err(Error::IntegrityFailed);
    }
    let mut statement = connection.prepare("PRAGMA cipher_integrity_check")?;
    if statement.query([])?.next()?.is_some() {
        return Err(Error::IntegrityFailed);
    }
    let mut statement = connection.prepare("PRAGMA foreign_key_check")?;
    if statement.query([])?.next()?.is_some() {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

fn backup_connection(source: &Connection, destination: &Path, key: &[u8; 32]) -> Result<()> {
    if destination.exists() {
        return Err(Error::DestinationExists);
    }
    ensure_parent(destination)?;
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let temporary = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut target = open_keyed(temporary.path(), key, false)?;
        target.pragma_update(None, "journal_mode", "DELETE")?;
        target.pragma_update(None, "synchronous", "FULL")?;
        let backup = rusqlite::backup::Backup::new(source, &mut target)?;
        backup.run_to_completion(128, Duration::from_millis(10), None)?;
        drop(backup);
        check_integrity(&target)?;
        target
            .close()
            .map_err(|(_, error)| Error::Database(error))?;
    }
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(destination)
        .map_err(|failure| {
            if failure.error.kind() == std::io::ErrorKind::AlreadyExists {
                Error::DestinationExists
            } else {
                Error::Io(failure.error)
            }
        })?;
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

fn validate_id(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 256 || value.contains('\0') {
        return Err(Error::InvalidInput);
    }
    if redaction::contains_sensitive(value) {
        return Err(Error::SensitiveData);
    }
    Ok(())
}

fn canonical_value(value: &Value) -> Value {
    match value {
        Value::Object(values) => {
            let mut keys = values.keys().collect::<Vec<_>>();
            keys.sort_unstable();
            Value::Object(
                keys.into_iter()
                    .map(|key| (key.clone(), canonical_value(&values[key])))
                    .collect(),
            )
        }
        Value::Array(values) => Value::Array(values.iter().map(canonical_value).collect()),
        _ => value.clone(),
    }
}

fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn private_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(test)]
mod command_evidence_tests;
#[cfg(test)]
mod migration_tests;
#[cfg(test)]
mod search_ranking_tests;
#[cfg(test)]
mod tests;
