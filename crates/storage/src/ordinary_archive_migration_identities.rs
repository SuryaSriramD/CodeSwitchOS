//! First migration pass: reserve identities only. Coverage here never asserts
//! copied conversation/domain bodies, accepted provider input, or activation.
use super::*;
use crate::request_claims::{HistoricalClaimPreparation, PreparedHistoricalClaim};
#[path = "ordinary_archive_migration_identity_source.rs"]
mod source_owner;
pub use source_owner::ArchiveIdentitySourceOwner;
pub(in crate::ordinary_archive) const KEY: &str = "ordinary.archive.v1.migration-identities";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveIdentityMigrationProgress {
    pub manifest_digest: String,
    pub journal_after_revision: u64,
    pub outbox_after_revision: u64,
    /// Exact original source currently being visited; no private body is copied.
    pub source: Option<ArchiveSourceReceipt>,
    pub next_identity: u64,
    pub visited_identities: u64,
    pub newly_reserved_identities: u64,
    pub observed_sources: u64,
    pub observed_source_chain: String,
    /// Only identity discovery is complete. This is never body-copy readiness.
    pub identity_scan_complete: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BodyAnchor {
    pub(super) revision: u64,
    pub(super) command_id: Uuid,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Checkpoint {
    format: u32,
    progress: ArchiveIdentityMigrationProgress,
    root_revision: u64,
    root_command: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body_anchor: Option<BodyAnchor>,
    mac: String,
}
fn checkpoint_mac(key: &[u8; 32], checkpoint: &Checkpoint) -> Result<Hmac<Sha256>> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
    mac.update(b"CodeSwitchOS/ordinary-archive/identity-checkpoint/v1\0");
    mac.update(&serde_json::to_vec(&(
        checkpoint.format,
        &checkpoint.progress,
        checkpoint.root_revision,
        checkpoint.root_command,
    ))?);
    if let Some(anchor) = &checkpoint.body_anchor {
        mac.update(b"\0body-copy-anchor/v1\0");
        mac.update(&serde_json::to_vec(anchor)?);
    }
    Ok(mac)
}
pub(super) fn initial(freeze: &ArchiveMigrationFreeze) -> Result<ArchiveIdentityMigrationProgress> {
    let digest = freeze.manifest.digest()?;
    Ok(ArchiveIdentityMigrationProgress {
        manifest_digest: digest.clone(),
        journal_after_revision: 0,
        outbox_after_revision: 0,
        source: None,
        next_identity: 0,
        visited_identities: 0,
        newly_reserved_identities: 0,
        observed_sources: 0,
        observed_source_chain: hex::encode(Sha256::digest(serde_json::to_vec(&(
            "ordinary-archive-observed-sources-v1",
            digest,
        ))?)),
        identity_scan_complete: freeze.manifest.journal.through_revision == 0
            && freeze.manifest.outbox_stages.through_revision == 0,
    })
}
pub(super) fn read_checkpoint(
    c: &Connection,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
) -> Result<(u64, ArchiveIdentityMigrationProgress)> {
    let (epoch, root_revision, root_command) =
        request_claims::historical_root_state(c, key)?.ok_or(Error::IntegrityFailed)?;
    if epoch != freeze.manifest.epoch {
        return Err(Error::IntegrityFailed);
    }
    let Some(proof) = inventory::authenticated_latest_projection_in(c, KEY)? else {
        return if root_revision == 1 {
            Ok((0, initial(freeze)?))
        } else {
            Err(Error::IntegrityFailed)
        };
    };
    if proof.ownership != application().ownership
        || !inventory::metadata_only_attribution_in(
            c,
            InventoryRecordKind::Command,
            &proof.command_id,
        )?
    {
        return Err(Error::IntegrityFailed);
    }
    let checkpoint: Checkpoint = serde_json::from_value(proof.projection)?;
    if checkpoint.format != INDEXED_RECORD_FORMAT
        || checkpoint.root_revision != root_revision
        || checkpoint.root_command.to_string() != root_command
        || !hash(&checkpoint.mac)
    {
        return Err(Error::IntegrityFailed);
    }
    checkpoint_mac(key, &checkpoint)?
        .verify_slice(&hex::decode(&checkpoint.mac).map_err(|_| Error::IntegrityFailed)?)
        .map_err(|_| Error::IntegrityFailed)?;
    if checkpoint.body_anchor.as_ref().is_some_and(|anchor| {
        anchor.revision == 0
            || anchor.command_id != checkpoint.root_command
            || !checkpoint.progress.identity_scan_complete
    }) {
        return Err(Error::IntegrityFailed);
    }
    let p = &checkpoint.progress;
    if p.manifest_digest != freeze.manifest.digest()?
        || p.journal_after_revision > freeze.manifest.journal.through_revision
        || p.outbox_after_revision > freeze.manifest.outbox_stages.through_revision
        || p.newly_reserved_identities > p.visited_identities
        || !hash(&p.observed_source_chain)
        || (p.outbox_after_revision > 0
            && p.journal_after_revision != freeze.manifest.journal.through_revision)
        || (p.source.is_none() && p.next_identity != 0)
    {
        return Err(Error::IntegrityFailed);
    }
    let complete = p.source.is_none()
        && p.journal_after_revision == freeze.manifest.journal.through_revision
        && p.outbox_after_revision == freeze.manifest.outbox_stages.through_revision;
    if p.identity_scan_complete != complete {
        return Err(Error::IntegrityFailed);
    }
    if let Some(source) = &p.source {
        let expected = if p.journal_after_revision < freeze.manifest.journal.through_revision {
            (SourceNamespace::Journal, p.journal_after_revision + 1)
        } else {
            (SourceNamespace::OutboxStages, p.outbox_after_revision + 1)
        };
        if (source.namespace, source.revision) != expected {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok((proof.result.revision, checkpoint.progress))
}
pub(super) fn original_at(
    c: &Connection,
    namespace: SourceNamespace,
    revision: u64,
) -> Result<String> {
    let mut q=c.prepare("SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 AND CAST(json_extract(result_json,'$.revision') AS INTEGER)=?2 LIMIT 2")?;
    let rows = q.query_map(params![namespace.key(), revision], |r| text(r, 0, 256))?;
    let ids = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    if ids.len() != 1 {
        return Err(Error::IntegrityFailed);
    }
    ids.into_iter().next().ok_or(Error::IntegrityFailed)
}
fn uuid_field(value: &Value, key: &str) -> Result<Uuid> {
    let text = value
        .get(key)
        .and_then(Value::as_str)
        .ok_or(Error::IntegrityFailed)?;
    let id = Uuid::parse_str(text).map_err(|_| Error::IntegrityFailed)?;
    if id.is_nil() || id.to_string() != text {
        return Err(Error::IntegrityFailed);
    }
    Ok(id)
}
/// The descriptor is a migration identity binding, explicitly not a live input
/// fingerprint or evidence that redacted source input was never admitted.
pub(super) fn identity(
    manifest: &str,
    project: Uuid,
    conversation: Uuid,
    turn: Uuid,
    request: Uuid,
) -> Result<RequestIdentity> {
    Ok(RequestIdentity {
        project_id: project,
        conversation_id: conversation,
        turn_id: turn,
        request_id: request,
        descriptor_digest: hex::encode(Sha256::digest(serde_json::to_vec(&(
            "CodeSwitchOS/ordinary-archive/historical-identity/v1",
            manifest,
            project,
            conversation,
            turn,
            request,
        ))?)),
    })
}
pub(super) fn identity_at(
    value: &Value,
    source: &ArchiveSourceReceipt,
    manifest: &str,
    requested: u64,
) -> Result<(Option<RequestIdentity>, u64)> {
    match source.namespace {
        SourceNamespace::Journal => {
            let object = value.as_object().ok_or(Error::IntegrityFailed)?;
            if object.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "conversations"
                        | "handoffs"
                        | "sourceSettlements"
                        | "failoverPolicies"
                        | "proposals"
                )
            }) {
                return Err(Error::IntegrityFailed);
            }
            let conversations = object
                .get("conversations")
                .and_then(Value::as_array)
                .ok_or(Error::IntegrityFailed)?;
            let mut selected = None;
            let mut count = 0u64;
            for conversation in conversations {
                // A missing/unknown project never becomes a fabricated owner.
                let project = uuid_field(conversation, "projectId")?;
                let conversation_id = uuid_field(conversation, "id")?;
                let turns = conversation
                    .get("turns")
                    .and_then(Value::as_array)
                    .ok_or(Error::IntegrityFailed)?;
                for turn in turns {
                    let turn_id = uuid_field(turn, "id")?;
                    let request_id = uuid_field(turn, "commandId")?;
                    if count == requested {
                        selected = Some(identity(
                            manifest,
                            project,
                            conversation_id,
                            turn_id,
                            request_id,
                        )?);
                    }
                    count = count.checked_add(1).ok_or(Error::InvalidInput)?;
                }
            }
            Ok((selected, count))
        }
        SourceNamespace::OutboxStages => {
            if source.authority != ArchiveSourceAuthority::InventoriedOriginal
                || value.get("format").and_then(Value::as_u64) != Some(1)
            {
                return Err(Error::IntegrityFailed);
            }
            let source_identity = value.get("identity").ok_or(Error::IntegrityFailed)?;
            let identity = identity(
                manifest,
                uuid_field(source_identity, "projectId")?,
                uuid_field(source_identity, "conversationId")?,
                uuid_field(source_identity, "turnId")?,
                uuid_field(source_identity, "originatingRequestId")?,
            )?;
            Ok(((requested == 0).then_some(identity), 1))
        }
    }
}
fn metadata(
    progress: &ArchiveIdentityMigrationProgress,
    source: &ArchiveSourceReceipt,
    identity: RequestIdentity,
) -> ProtectedRequestRecord {
    let provenance = match source.namespace {
        SourceNamespace::Journal => RequestProvenance::FrozenJournal {
            manifest_digest: progress.manifest_digest.clone(),
            source_revision: source.revision,
            source_digest: source.raw_json_sha256.clone(),
        },
        SourceNamespace::OutboxStages => RequestProvenance::RetainedInput {
            manifest_digest: progress.manifest_digest.clone(),
            stage_revision: source.revision,
            source_digest: source.raw_json_sha256.clone(),
        },
    };
    ProtectedRequestRecord {
        format: FORMAT,
        identity,
        provenance,
        publication_digest: None,
    }
}
fn next_source(
    c: &Connection,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
    p: &mut ArchiveIdentityMigrationProgress,
) -> Result<ArchiveSourceProof> {
    let (namespace, revision) =
        if p.journal_after_revision < freeze.manifest.journal.through_revision {
            (SourceNamespace::Journal, p.journal_after_revision + 1)
        } else {
            (SourceNamespace::OutboxStages, p.outbox_after_revision + 1)
        };
    let through = match namespace {
        SourceNamespace::Journal => freeze.manifest.journal.through_revision,
        SourceNamespace::OutboxStages => freeze.manifest.outbox_stages.through_revision,
    };
    if revision > through {
        return Err(Error::IntegrityFailed);
    }
    let id = original_at(c, namespace, revision)?;
    let proof = sources::capture_in(c, key, namespace, &id, revision)?;
    accept_source(c, key, freeze, p, proof.receipt())?;
    Ok(proof)
}
fn accept_source(
    c: &Connection,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
    p: &mut ArchiveIdentityMigrationProgress,
    source: &ArchiveSourceReceipt,
) -> Result<()> {
    let (namespace, revision, through) =
        if p.journal_after_revision < freeze.manifest.journal.through_revision {
            (
                SourceNamespace::Journal,
                p.journal_after_revision + 1,
                freeze.manifest.journal.through_revision,
            )
        } else {
            (
                SourceNamespace::OutboxStages,
                p.outbox_after_revision + 1,
                freeze.manifest.outbox_stages.through_revision,
            )
        };
    if source.namespace != namespace
        || source.revision != revision
        || revision > through
        || original_at(c, namespace, revision)? != source.command_id
    {
        return Err(Error::IntegrityFailed);
    }
    sources::receipt_metadata_in(c, source)?;
    let retained = observations::read(c, key, freeze, namespace, revision)?;
    if let Some(prior) = &p.source {
        if retained.as_ref() != Some(source) {
            return Err(Error::IntegrityFailed);
        }
        if prior != source {
            return Err(Error::IntegrityFailed);
        }
    } else {
        if retained.is_some() {
            return Err(Error::IntegrityFailed);
        }
        if revision == through {
            let frozen = match namespace {
                SourceNamespace::Journal => freeze.journal_original.as_ref(),
                SourceNamespace::OutboxStages => freeze.outbox_original.as_ref(),
            };
            if frozen != Some(source) {
                return Err(Error::IntegrityFailed);
            }
        }
        p.source = Some(source.clone());
        p.observed_sources = p
            .observed_sources
            .checked_add(1)
            .ok_or(Error::InvalidInput)?;
        p.observed_source_chain = hex::encode(Sha256::digest(serde_json::to_vec(&(
            "ordinary-archive-source-observation-v1",
            &p.observed_source_chain,
            source,
        ))?));
    }
    Ok(())
}
pub(super) fn guarded_freeze(c: &Connection, key: &[u8; 32]) -> Result<ArchiveMigrationFreeze> {
    let freeze = read(c, key)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    verify_head(
        c,
        freeze.journal_original.as_ref(),
        SourceNamespace::Journal,
    )?;
    verify_head(
        c,
        freeze.outbox_original.as_ref(),
        SourceNamespace::OutboxStages,
    )?;
    match publication::activation(c) {
        Err(Error::RequestClaimArchiveUnavailable) => {}
        Err(error) => return Err(error),
        Ok(_) => return Err(Error::InvalidInput),
    }
    Ok(freeze)
}
impl Store {
    pub fn archive_identity_migration_progress(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ArchiveIdentityMigrationProgress> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let freeze = guarded_freeze(&tx, &self.key)?;
        let (_, progress) = read_checkpoint(&tx, &self.key, &freeze)?;
        tx.commit()?;
        Ok(progress)
    }
    /// Visits at most one historical identity from one source of at most 16 MiB.
    /// Every original journal version is visited before retained outbox stages.
    /// The returned state is historical only and never contains FreshRequestClaim.
    pub fn step_archive_migration_identities(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ArchiveIdentityMigrationProgress> {
        self.step_archive_migration_identities_observed(dispatch, |_| Ok(()))
    }
    fn step_archive_migration_identities_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveIdentityMigrationProgress> {
        self.step_archive_migration_identities_cached(dispatch, None, observer)
    }
    pub fn step_archive_migration_identities_from_source(
        &self,
        dispatch: &DispatchGuard<'_>,
        owner: &ArchiveIdentitySourceOwner,
    ) -> Result<ArchiveIdentityMigrationProgress> {
        self.step_archive_migration_identities_cached(dispatch, Some(owner), |_| Ok(()))
    }
    fn step_archive_migration_identities_cached(
        &self,
        dispatch: &DispatchGuard<'_>,
        owner: Option<&ArchiveIdentitySourceOwner>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveIdentityMigrationProgress> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        let freeze = if owner.is_some() {
            super::source_owner::guarded_metadata_freeze(&tx, &self.key)?
        } else {
            guarded_freeze(&tx, &self.key)?
        };
        let (revision, mut progress) = read_checkpoint(&tx, &self.key, &freeze)?;
        if progress.identity_scan_complete {
            return Ok(progress);
        }
        let new_source = progress.source.is_none();
        let opened;
        let proof = if let Some(owner) = owner {
            owner.validate(&tx, &self.key, &freeze, &mut progress)?;
            owner.proof()
        } else {
            opened = next_source(&tx, &self.key, &freeze, &mut progress)?;
            &opened
        };
        let index = progress.next_identity;
        let (source_identity, count) = if let Some(owner) = owner {
            owner.identity(index)?
        } else {
            let original = sources::json_in(&tx, &self.key, proof)?;
            identity_at(&original, proof.receipt(), &progress.manifest_digest, index)?
        };
        if let Some(owner) = owner {
            if index + u64::from(source_identity.is_some()) == count {
                owner.validate_completion(&tx, &self.key, &freeze)?;
            }
        }
        if index > count || (index == count && index != 0) {
            return Err(Error::IntegrityFailed);
        }
        let request = source_identity.map(|value| metadata(&progress, proof.receipt(), value));
        let command = Uuid::new_v4();
        let mut claim: Option<Box<PreparedHistoricalClaim>> = None;
        if let Some(request) = &request {
            match request_claims::prepare_historical_claim(
                &tx,
                &self.key,
                freeze.manifest.epoch,
                request,
                command,
            )? {
                HistoricalClaimPreparation::New(prepared) => {
                    progress.newly_reserved_identities = progress
                        .newly_reserved_identities
                        .checked_add(1)
                        .ok_or(Error::InvalidInput)?;
                    claim = Some(prepared);
                }
                HistoricalClaimPreparation::Existing(receipt) => {
                    if !receipt.duplicate {
                        return Err(Error::IntegrityFailed);
                    }
                    // Every duplicate still independently authenticates protected
                    // original provenance; a seed never upgrades retained input.
                    let original = metadata_in(
                        &tx,
                        &self.key,
                        request.identity.project_id,
                        request.identity.request_id,
                    )?
                    .ok_or(Error::IntegrityFailed)?;
                    if matches!(original.provenance, RequestProvenance::Live)
                        || (matches!(request.provenance, RequestProvenance::FrozenJournal { .. })
                            && matches!(
                                original.provenance,
                                RequestProvenance::RetainedInput { .. }
                            ))
                    {
                        return Err(Error::IntegrityFailed);
                    }
                }
            }
            progress.visited_identities = progress
                .visited_identities
                .checked_add(1)
                .ok_or(Error::InvalidInput)?;
        }
        if index + u64::from(request.is_some()) == count {
            match proof.receipt().namespace {
                SourceNamespace::Journal => {
                    progress.journal_after_revision = proof.receipt().revision
                }
                SourceNamespace::OutboxStages => {
                    progress.outbox_after_revision = proof.receipt().revision
                }
            }
            progress.source = None;
            progress.next_identity = 0;
        } else {
            progress.next_identity += 1;
        }
        progress.identity_scan_complete = progress.source.is_none()
            && progress.journal_after_revision == freeze.manifest.journal.through_revision
            && progress.outbox_after_revision == freeze.manifest.outbox_stages.through_revision;
        let new_identity = claim.is_some();
        let claim = match claim {
            Some(claim) => claim,
            None => Box::new(request_claims::prepare_historical_checkpoint(
                &tx,
                &self.key,
                freeze.manifest.epoch,
                command,
            )?),
        };
        let (_, previous_root, _) =
            request_claims::historical_root_state(&tx, &self.key)?.ok_or(Error::IntegrityFailed)?;
        let mut checkpoint = Checkpoint {
            format: INDEXED_RECORD_FORMAT,
            progress: progress.clone(),
            root_revision: previous_root.checked_add(1).ok_or(Error::InvalidInput)?,
            root_command: command,
            body_anchor: None,
            mac: String::new(),
        };
        checkpoint.mac = hex::encode(
            checkpoint_mac(&self.key, &checkpoint)?
                .finalize()
                .into_bytes(),
        );
        let events = [claim.root_event()?];
        let owner = application();
        let checkpoint_inventory = CommitInventory {
            primary: owner.clone(),
            command: owner.clone(),
            companions: Default::default(),
            events: if new_identity {
                vec![]
            } else {
                vec![owner.clone()]
            },
        };
        let checkpoint_command = if new_identity {
            Uuid::new_v4()
        } else {
            command
        }
        .to_string();
        let checkpoint_value = serde_json::to_value(checkpoint)?;
        let checkpoint_events = if new_identity { &[][..] } else { &events[..] };
        let prepared = commit_engine::PreparedCommit::new(
            KEY,
            revision,
            &checkpoint_command,
            &checkpoint_value,
            checkpoint_events,
            &[],
            &[],
            Some(&checkpoint_inventory),
            claim.additional_commit_bytes()?,
        )?;
        claim.validate(&tx, &self.key)?;
        let source_commit_bytes = if new_source {
            observations::publish(&tx, &self.key, &freeze, proof.receipt(), &mut observer)?
        } else {
            0
        };
        let claim_bytes = claim.additional_commit_bytes()?;
        if prepared
            .commit_bytes
            .checked_add(claim_bytes)
            .and_then(|n| n.checked_add(source_commit_bytes))
            .is_none_or(|n| n > MAX_COMMIT_BYTES)
        {
            return Err(Error::InvalidInput);
        }
        if new_identity {
            let request = request.as_ref().ok_or(Error::IntegrityFailed)?;
            let key = request.identity.request_key();
            let command = command.to_string();
            let inventory = CommitInventory {
                primary: request.attribution(),
                command: request.attribution(),
                companions: Default::default(),
                events: vec![owner],
            };
            let value = serde_json::to_value(request)?;
            let parent = commit_engine::PreparedCommit::new(
                &key,
                0,
                &command,
                &value,
                &events,
                &[],
                &[],
                Some(&inventory),
                0,
            )?;
            if parent
                .commit_bytes
                .checked_add(prepared.commit_bytes)
                .and_then(|n| n.checked_add(claim_bytes))
                .and_then(|n| n.checked_add(source_commit_bytes))
                .is_none_or(|n| n > MAX_COMMIT_BYTES)
            {
                return Err(Error::InvalidInput);
            }
            let receipt = parent.apply(&tx, &self.key, &mut observer)?;
            if receipt.duplicate {
                return Err(Error::IntegrityFailed);
            }
            claim.publish(&tx, &receipt)?;
            let checkpoint_receipt = prepared.apply(&tx, &self.key, &mut observer)?;
            if checkpoint_receipt.duplicate {
                return Err(Error::IntegrityFailed);
            }
        } else {
            let receipt = prepared.apply(&tx, &self.key, &mut observer)?;
            if receipt.duplicate {
                return Err(Error::IntegrityFailed);
            }
            claim.publish(&tx, &receipt)?;
        }
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(progress)
    }
}

/// The body pass advances the same immutable root authority and reanchors this
/// already-complete identity result without changing any first request receipt.
pub(super) fn body_anchor(
    c: &Connection,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
) -> Result<(u64, ArchiveIdentityMigrationProgress, Option<BodyAnchor>)> {
    let (revision, progress) = read_checkpoint(c, key, freeze)?;
    let anchor = if revision == 0 {
        None
    } else {
        let proof =
            inventory::authenticated_latest_projection_in(c, KEY)?.ok_or(Error::IntegrityFailed)?;
        serde_json::from_value::<Checkpoint>(proof.projection)?.body_anchor
    };
    Ok((revision, progress, anchor))
}
pub(super) fn body_checkpoint_value(
    key: &[u8; 32],
    progress: ArchiveIdentityMigrationProgress,
    root_revision: u64,
    command: Uuid,
    body_revision: u64,
) -> Result<Value> {
    if !progress.identity_scan_complete
        || root_revision == 0
        || command.is_nil()
        || body_revision == 0
    {
        return Err(Error::InvalidInput);
    }
    let mut checkpoint = Checkpoint {
        format: INDEXED_RECORD_FORMAT,
        progress,
        root_revision,
        root_command: command,
        body_anchor: Some(BodyAnchor {
            revision: body_revision,
            command_id: command,
        }),
        mac: String::new(),
    };
    checkpoint.mac = hex::encode(checkpoint_mac(key, &checkpoint)?.finalize().into_bytes());
    Ok(serde_json::to_value(checkpoint)?)
}

#[cfg(test)]
#[path = "ordinary_archive_migration_tests.rs"]
mod tests;
