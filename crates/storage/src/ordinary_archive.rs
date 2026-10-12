//! Dormant ordinary-history contracts. These records grant no admission,
//! migration activation, content cleanup, or provider execution authority.
use super::*;

#[path = "ordinary_archive_records.rs"]
mod records;
pub use records::*;
#[path = "ordinary_archive_publication.rs"]
mod publication;
pub use publication::{
    ArchiveAuxiliaryOriginIntent, ArchiveAuxiliaryOriginReceipt, ArchiveDomainAccountingBlocker,
    ArchiveDomainAccountingRecord, ArchiveDomainAccountingVersion, ArchiveDomainBackfillPhase,
    ArchiveDomainBackfillProgress, ArchiveDomainBackfillRun, ArchiveDomainBackfillStep,
    ArchiveDomainCreateIntent, ArchiveDomainOriginBackfillIntent,
    ArchiveDomainOriginBackfillReceipt, ArchiveDomainOriginCensus, ArchiveDomainOriginScope,
    ArchivePublicationReceipt, ArchiveRequestDomain, ArchiveWriterSettlementIntent,
};
#[path = "ordinary_archive_reads.rs"]
mod reads;
pub use reads::*;
#[path = "ordinary_archive_sources.rs"]
mod sources;
pub use sources::*;
#[path = "ordinary_archive_migration.rs"]
mod migration;
#[cfg(unix)]
pub(crate) use migration::fresh_bootstrap_from_creation;
pub(crate) use migration::guard_legacy_writes;
pub use migration::*;

pub(super) fn verify_index_schema(c: &Connection) -> Result<()> {
    c.prepare("SELECT project_id,conversation_id,record_command_id,record_revision,title,title_folded,provider,updated_at,phase,needs_attention FROM ordinary_archive_catalog LIMIT 0")?;
    c.prepare("SELECT project_id,conversation_id,ordinal,turn_id,request_id,record_command_id,record_revision,closed FROM ordinary_archive_turns LIMIT 0")?;
    c.prepare("SELECT project_id,conversation_id,request_id,record_command_id,record_revision FROM ordinary_archive_active LIMIT 0")?;
    let version: Option<u32> = c
        .query_row(
            "SELECT version FROM storage_format_versions WHERE format='ordinary_archive_records'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if version != Some(INDEXED_RECORD_FORMAT) {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

pub const NAMESPACE: &str = "ordinary.archive.v1.";
// Covers any body that fit in an original journal commit without increasing
// its input/event bounds. Future native DTO readers retain their own limits.
pub const MAX_BODY_BYTES: u64 = MAX_COMMIT_BYTES as u64;
const FORMAT: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestIdentity {
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub turn_id: Uuid,
    pub descriptor_digest: String,
}
impl RequestIdentity {
    pub fn validate(&self) -> Result<()> {
        if [
            self.request_id,
            self.project_id,
            self.conversation_id,
            self.turn_id,
        ]
        .iter()
        .any(Uuid::is_nil)
            || !hash(&self.descriptor_digest)
        {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
    pub fn request_key(&self) -> String {
        request_key(self.request_id)
    }
    pub fn turn_key(&self) -> String {
        turn_key(self.project_id, self.turn_id)
    }
}

/// Only identity and source digests belong in protected metadata. In
/// particular, no prompt, title, raw output, file path, or BlobRef is permitted.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProtectedRequestRecord {
    pub format: u32,
    pub identity: RequestIdentity,
    pub provenance: RequestProvenance,
    /// Derived by the native typed publisher, anchored by the original claim
    /// projection. Legacy absence never acquires a new publication authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication_digest: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RequestProvenance {
    Live,
    FrozenJournal {
        manifest_digest: String,
        source_revision: u64,
        source_digest: String,
    },
    /// A retained input never becomes an accepted provider submission during migration.
    RetainedInput {
        manifest_digest: String,
        stage_revision: u64,
        source_digest: String,
    },
}
impl ProtectedRequestRecord {
    pub fn validate(&self) -> Result<()> {
        version(self.format)?;
        self.identity.validate()?;
        if self
            .publication_digest
            .as_deref()
            .is_some_and(|value| !hash(value))
        {
            return Err(Error::InvalidInput);
        }
        match &self.provenance {
            RequestProvenance::Live => Ok(()),
            RequestProvenance::FrozenJournal {
                manifest_digest,
                source_revision,
                source_digest,
            }
            | RequestProvenance::RetainedInput {
                manifest_digest,
                stage_revision: source_revision,
                source_digest,
            } if *source_revision > 0
                && *source_revision <= i64::MAX as u64
                && hash(manifest_digest)
                && hash(source_digest) =>
            {
                Ok(())
            }
            _ => Err(Error::InvalidInput),
        }
    }
    pub fn attribution(&self) -> InventoryAttribution {
        protected(self.identity.project_id)
    }
}

/// The body is encrypted separately and contains conversation metadata only,
/// never a growing array of turns. Native readers still validate its domain DTO.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationRecord {
    pub format: u32,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub body: BlobRef,
}
impl ConversationRecord {
    pub fn validate(&self) -> Result<()> {
        version(self.format)?;
        if self.project_id.is_nil() || self.conversation_id.is_nil() {
            return Err(Error::InvalidInput);
        }
        body(&self.body)
    }
    pub fn key(&self) -> String {
        conversation_key(self.project_id, self.conversation_id)
    }
    pub fn attribution(&self) -> InventoryAttribution {
        content(self.project_id, &self.body)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TurnRecord {
    pub format: u32,
    pub identity: RequestIdentity,
    pub body: BlobRef,
}
impl TurnRecord {
    pub fn validate(&self) -> Result<()> {
        version(self.format)?;
        self.identity.validate()?;
        body(&self.body)
    }
    pub fn key(&self) -> String {
        self.identity.turn_key()
    }
    pub fn attribution(&self) -> InventoryAttribution {
        content(self.identity.project_id, &self.body)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RedactionTombstone {
    pub format: u32,
    pub identity: RequestIdentity,
    pub lifecycle_generation: u64,
    pub lifecycle_revision: u64,
    pub lifecycle_command_id: String,
    pub reason: RedactionReason,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RedactionReason {
    ProjectDeletion,
}
impl RedactionTombstone {
    pub fn validate(&self) -> Result<()> {
        version(self.format)?;
        self.identity.validate()?;
        if self.lifecycle_generation == 0
            || self.lifecycle_revision == 0
            || self.lifecycle_revision > i64::MAX as u64
        {
            return Err(Error::InvalidInput);
        }
        validate_id(&self.lifecycle_command_id)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SourceNamespace {
    Journal,
    OutboxStages,
}
impl SourceNamespace {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Journal => "desktop.direct-chat-journal.v1",
            Self::OutboxStages => "ordinary-chat.outbox-stage.v1",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FrozenSource {
    pub namespace: SourceNamespace,
    pub through_revision: u64,
    pub last_command_id: Option<String>,
    pub last_projection_digest: Option<String>,
}
impl FrozenSource {
    fn validate(&self, namespace: SourceNamespace) -> Result<()> {
        if self.namespace != namespace || self.through_revision > i64::MAX as u64 {
            return Err(Error::InvalidInput);
        }
        match (&self.last_command_id, &self.last_projection_digest) {
            (None, None) if self.through_revision == 0 => Ok(()),
            (Some(id), Some(digest)) if self.through_revision > 0 && hash(digest) => {
                validate_id(id)
            }
            _ => Err(Error::InvalidInput),
        }
    }
}
/// A serialized proposal/checkpoint contract, not proof that copying or source
/// coverage occurred. No production initializer consumes this into authority.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MigrationManifest {
    pub format: u32,
    /// Copy identity only; never a post-restore admission epoch.
    pub epoch: Uuid,
    pub restore_policy: RestorePolicy,
    pub journal: FrozenSource,
    pub outbox_stages: FrozenSource,
    /// Existing historical evidence boundary remains independent of the new freeze.
    pub evidence_backfill_through_journal_revision: u64,
    /// Digest of the validated complete legacy-import source manifest.
    pub legacy_import_digest: String,
}
/// An older backup cannot establish non-use for requests created after it.
/// Final activation must implement native current-process freshness and a new
/// admission epoch; authenticated restored roots alone cannot do so.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RestorePolicy {
    HistoricalOnlyUntilNativeFreshness,
}
impl MigrationManifest {
    pub fn validate(&self) -> Result<()> {
        version(self.format)?;
        if self.epoch.is_nil()
            || !hash(&self.legacy_import_digest)
            || self.evidence_backfill_through_journal_revision > self.journal.through_revision
        {
            return Err(Error::InvalidInput);
        }
        self.journal.validate(SourceNamespace::Journal)?;
        self.outbox_stages.validate(SourceNamespace::OutboxStages)
    }
    pub fn digest(&self) -> Result<String> {
        self.validate()?;
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
            "ordinary-archive-source-v1",
            self,
        ))?)))
    }
    pub fn key(&self) -> String {
        format!("{NAMESPACE}migration.{}", self.epoch)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MigrationCheckpoint {
    pub format: u32,
    pub manifest_digest: String,
    pub journal_after_revision: u64,
    pub outbox_after_revision: u64,
    pub copied_records: u64,
    pub validated_records: u64,
}
impl MigrationCheckpoint {
    pub fn validate(&self, manifest: &MigrationManifest) -> Result<()> {
        version(self.format)?;
        if self.manifest_digest != manifest.digest()?
            || self.journal_after_revision > manifest.journal.through_revision
            || self.outbox_after_revision > manifest.outbox_stages.through_revision
            || self.validated_records > self.copied_records
        {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
}

/// Read evidence only. Neither a deserialized record nor Present is a fresh claim.
#[derive(Debug)]
pub enum ExactRequestRead {
    Present {
        request: ProtectedRequestRecord,
        turn: TurnRecord,
        body: Vec<u8>,
    },
    Redacted {
        request: ProtectedRequestRecord,
        tombstone: RedactionTombstone,
    },
    RecoveryRequired {
        reason: RecoveryReason,
    },
}
#[derive(Debug, PartialEq, Eq)]
pub enum RecoveryReason {
    ArchiveUnavailable,
    RequestNotOccupied,
    RetainedInputNotAccepted,
    ContentUnavailable,
    LifecycleClosed,
    AuthenticationUnavailable,
    DiscoveryRepairRequired,
}

impl Store {
    /// Authenticate exact historical identity independently of loaded UI pages.
    /// Missing content is never absence of a claim. Missing/damaged identity or
    /// content authority returns recovery-only; operational failures stay errors.
    pub fn read_ordinary_archive_request(
        &self,
        blobs: &BlobStore,
        project: Uuid,
        request: Uuid,
    ) -> Result<ExactRequestRead> {
        let gate = self.dispatch_guard()?;
        self.read_ordinary_archive_request_with_dispatch(&gate, blobs, project, request)
    }
    /// Keep native access/session checks and exact recovery beneath the same
    /// application dispatch guard. No nested gate acquisition occurs.
    pub fn read_ordinary_archive_request_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        project: Uuid,
        request: Uuid,
    ) -> Result<ExactRequestRead> {
        self.dispatch_gate.validate(dispatch)?;
        if project.is_nil() || request.is_nil() {
            return Err(Error::InvalidInput);
        }
        match self.read_ordinary_archive_request_guarded(blobs, project, request) {
            Err(
                Error::IntegrityFailed
                | Error::Json(_)
                | Error::BlobAuthenticationFailed
                | Error::InvalidInput,
            ) => Ok(ExactRequestRead::RecoveryRequired {
                reason: RecoveryReason::AuthenticationUnavailable,
            }),
            result => result,
        }
    }
    fn read_ordinary_archive_request_guarded(
        &self,
        blobs: &BlobStore,
        project: Uuid,
        request: Uuid,
    ) -> Result<ExactRequestRead> {
        let Some(metadata) = self.ordinary_archive_metadata(project, request)? else {
            return Ok(ExactRequestRead::RecoveryRequired {
                reason: match self.inspect_request_claim(project, request)? {
                    RequestClaimInspection::Unavailable => RecoveryReason::ArchiveUnavailable,
                    _ => RecoveryReason::RequestNotOccupied,
                },
            });
        };
        if let Some((_, tombstone)) = self.archive_head::<RedactionTombstone>(
            &redaction_key(request),
            &protected(project).ownership,
        )? {
            tombstone.validate()?;
            if tombstone.identity != metadata.identity {
                return Err(Error::IntegrityFailed);
            }
            self.authenticate_tombstone_lifecycle(&tombstone)?;
            return Ok(ExactRequestRead::Redacted {
                request: metadata,
                tombstone,
            });
        }
        if matches!(metadata.provenance, RequestProvenance::RetainedInput { .. }) {
            return Ok(ExactRequestRead::RecoveryRequired {
                reason: RecoveryReason::RetainedInputNotAccepted,
            });
        }
        if !self.archive_content_lifecycle_open(project)? {
            return Ok(ExactRequestRead::RecoveryRequired {
                reason: RecoveryReason::LifecycleClosed,
            });
        }
        let Some((_, turn_value)) = self.archive_head::<Value>(
            &metadata.identity.turn_key(),
            &InventoryOwnership::project(project.to_string()),
        )?
        else {
            return Ok(ExactRequestRead::RecoveryRequired {
                reason: RecoveryReason::ContentUnavailable,
            });
        };
        // Exact recovery keeps its original compact return shape. Indexed
        // records additionally authenticate their parent publication before
        // normalization; paging exposes ordinal/closed metadata separately.
        let turn = if turn_value.get("format").and_then(Value::as_u64)
            == Some(INDEXED_RECORD_FORMAT as u64)
        {
            let indexed: IndexedTurnRecord = serde_json::from_value(turn_value)?;
            indexed.validate()?;
            TurnRecord {
                format: FORMAT,
                identity: indexed.identity,
                body: indexed.body,
            }
        } else {
            serde_json::from_value::<TurnRecord>(turn_value)?
        };
        turn.validate()?;
        if turn.identity != metadata.identity {
            return Err(Error::IntegrityFailed);
        }
        crate::evidence_read_budget::archive_body(&turn.body)?;
        let bytes = match blobs.get(&turn.body) {
            Ok(bytes) => bytes,
            Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ExactRequestRead::RecoveryRequired {
                    reason: RecoveryReason::ContentUnavailable,
                });
            }
            Err(error) => return Err(error),
        };
        Ok(ExactRequestRead::Present {
            request: metadata,
            turn,
            body: bytes,
        })
    }

    /// Persist metadata-only redaction before any future cleanup. The actual
    /// deleting lifecycle is authenticated natively; a caller revision is not
    /// sufficient. This does not remove data or return cleanup authority.
    pub fn tombstone_ordinary_archive_request(
        &self,
        project: Uuid,
        request: Uuid,
    ) -> Result<CommitResult> {
        self.tombstone_ordinary_archive_observed(project, request, |_| Ok(()))
    }

    fn tombstone_ordinary_archive_observed(
        &self,
        project: Uuid,
        request: Uuid,
        observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        let gate = self.dispatch_guard()?;
        let metadata = self
            .ordinary_archive_metadata(project, request)?
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        let key = redaction_key(request);
        if let Some((receipt, original)) =
            self.archive_head::<RedactionTombstone>(&key, &protected(project).ownership)?
        {
            original.validate()?;
            if original.identity != metadata.identity {
                return Err(Error::IntegrityFailed);
            }
            self.authenticate_tombstone_lifecycle(&original)?;
            return Ok(CommitResult {
                duplicate: true,
                ..receipt
            });
        }
        {
            let c = self.lock()?;
            match publication::activation(&c) {
                Ok(active)
                    if active.migration.is_some()
                        && self.archive_cleanup_blocked_in(&c, project)? =>
                {
                    return Err(Error::RequestClaimArchiveUnavailable)
                }
                Ok(_) | Err(Error::RequestClaimArchiveUnavailable) => {}
                Err(error) => return Err(error),
            }
        }
        let life_key = format!("project.lifecycle.v1.{project}");
        let (receipt, state) = self
            .archive_head::<Lifecycle>(
                &life_key,
                &InventoryOwnership::project(project.to_string()),
            )?
            .ok_or(Error::IntegrityFailed)?;
        state.validate(project)?;
        if state.state != "deleting" {
            return Err(Error::IntegrityFailed);
        }
        let lifecycle_command_id = self
            .latest_command_id(&life_key)?
            .ok_or(Error::IntegrityFailed)?;
        {
            let connection = self.lock()?;
            if !inventory::metadata_only_attribution_in(
                &connection,
                InventoryRecordKind::Command,
                &lifecycle_command_id,
            )? || !inventory::metadata_only_attribution_in(
                &connection,
                InventoryRecordKind::Projection,
                &life_key,
            )? {
                return Err(Error::IntegrityFailed);
            }
        }
        let tombstone = RedactionTombstone {
            format: FORMAT,
            identity: metadata.identity,
            lifecycle_generation: state.generation,
            lifecycle_revision: receipt.revision,
            lifecycle_command_id,
            reason: RedactionReason::ProjectDeletion,
        };
        tombstone.validate()?;
        let attribution = protected(project);
        self.commit_observed_with_inventory(
            &gate,
            &key,
            0,
            &format!("{NAMESPACE}redaction.{request}"),
            &serde_json::to_value(tombstone)?,
            &[],
            &[],
            &[ProjectionGuard {
                key: life_key,
                expected_revision: receipt.revision,
            }],
            Some(&CommitInventory {
                primary: attribution.clone(),
                command: attribution,
                companions: Default::default(),
                events: vec![],
            }),
            observer,
        )
    }

    fn ordinary_archive_metadata(
        &self,
        project: Uuid,
        request: Uuid,
    ) -> Result<Option<ProtectedRequestRecord>> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = metadata_in(&tx, &self.key, project, request)?;
        tx.commit()?;
        Ok(value)
    }

    /// Both absence and latest discovery use retained immutable commands. A
    /// mutable missing/rolled-back head cannot overwrite known history.
    fn archive_head<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
        owner: &InventoryOwnership,
    ) -> Result<Option<(CommitResult, T)>> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let Some(mut proof) = inventory::authenticated_latest_projection_in(&tx, key)? else {
            return Ok(None);
        };
        if key.starts_with(NAMESPACE)
            && proof.projection.get("format").and_then(Value::as_u64)
                == Some(INDEXED_RECORD_FORMAT as u64)
        {
            proof = publication::bound_head_in(&tx, &self.key, key, owner)?
                .ok_or(Error::IntegrityFailed)?;
        }
        if &proof.ownership != owner {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        Ok(Some((
            proof.result,
            serde_json::from_value(proof.projection)?,
        )))
    }
    fn authenticate_tombstone_lifecycle(&self, tombstone: &RedactionTombstone) -> Result<()> {
        let project = tombstone.identity.project_id;
        let proof = self
            .authenticated_command_projection(
                &format!("project.lifecycle.v1.{project}"),
                &tombstone.lifecycle_command_id,
            )?
            .ok_or(Error::IntegrityFailed)?;
        let state: Lifecycle = serde_json::from_value(proof.projection)?;
        state.validate(project)?;
        if proof.ownership != InventoryOwnership::project(project.to_string())
            || proof.result.revision != tombstone.lifecycle_revision
            || state.generation != tombstone.lifecycle_generation
            || state.state != "deleting"
        {
            return Err(Error::IntegrityFailed);
        }
        let connection = self.lock()?;
        if !inventory::metadata_only_attribution_in(
            &connection,
            InventoryRecordKind::Command,
            &tombstone.lifecycle_command_id,
        )? {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    fn archive_content_lifecycle_open(&self, project: Uuid) -> Result<bool> {
        let Some((_, state)) = self.archive_head::<Lifecycle>(
            &format!("project.lifecycle.v1.{project}"),
            &InventoryOwnership::project(project.to_string()),
        )?
        else {
            return Ok(true);
        };
        state.validate(project)?;
        Ok(state.state == "active")
    }
}

fn metadata_in(
    c: &Connection,
    key_material: &[u8; 32],
    project: Uuid,
    request: Uuid,
) -> Result<Option<ProtectedRequestRecord>> {
    let RequestClaimInspection::Occupied {
        conversation_id,
        turn_id,
        descriptor_digest,
        ..
    } = request_claims::inspect_request_claim_in(c, key_material, project, request)?
    else {
        return Ok(None);
    };
    let proof = request_claims::original_request_projection_in(c, key_material, project, request)?
        .ok_or(Error::IntegrityFailed)?;
    if proof.ownership != protected(project).ownership {
        return Err(Error::IntegrityFailed);
    }
    let metadata: ProtectedRequestRecord = serde_json::from_value(proof.projection)?;
    metadata.validate()?;
    if metadata.identity
        != (RequestIdentity {
            request_id: request,
            project_id: project,
            conversation_id,
            turn_id,
            descriptor_digest,
        })
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some(metadata))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lifecycle {
    schema_version: u32,
    project_id: Uuid,
    generation: u64,
    state: String,
}
impl Lifecycle {
    fn validate(&self, project: Uuid) -> Result<()> {
        if self.schema_version != 1
            || self.project_id != project
            || self.generation == 0
            || !matches!(self.state.as_str(), "active" | "deleting" | "deleted")
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
pub fn request_key(request: Uuid) -> String {
    format!("{NAMESPACE}request.{request}")
}
pub fn conversation_key(project: Uuid, conversation: Uuid) -> String {
    format!("{NAMESPACE}conversation.{project}.{conversation}")
}
pub fn turn_key(project: Uuid, turn: Uuid) -> String {
    format!("{NAMESPACE}turn.{project}.{turn}")
}
pub fn redaction_key(request: Uuid) -> String {
    format!("{NAMESPACE}redaction.{request}")
}
fn version(value: u32) -> Result<()> {
    if value == FORMAT {
        Ok(())
    } else {
        Err(Error::InvalidInput)
    }
}
fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn body(reference: &BlobRef) -> Result<()> {
    if !hash(&reference.hash) || reference.size == 0 || reference.size > MAX_BODY_BYTES {
        Err(Error::InvalidInput)
    } else {
        Ok(())
    }
}
fn protected(project: Uuid) -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![project.to_string()],
        },
        resources: vec![],
    }
}
fn content(project: Uuid, reference: &BlobRef) -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership::project(project.to_string()),
        resources: vec![InventoryResource::blob(reference)],
    }
}

#[cfg(test)]
#[path = "ordinary_archive_tests.rs"]
mod tests;
