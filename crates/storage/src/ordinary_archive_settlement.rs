//! Metadata-only native writer settlement. A transcript phase, renderer UUID,
//! saved verdict or historical receipt cannot clear the current owner pointer.
use super::*;
use crate::{AuthenticatedAnchoredProjection, DirectChatWriterKeyObservation};
use hmac::{Hmac, Mac};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct NativeSettlementRecord {
    epoch: Uuid,
    identity: RequestIdentity,
    active_revision: u64,
    lifecycle_revision: u64,
    native_digest: String,
}
impl NativeSettlementRecord {
    pub(super) fn validate(&self, update: &UpdateRecord) -> Result<()> {
        self.identity.validate()?;
        if self.epoch.is_nil()
            || self.identity.project_id != update.project_id
            || self.identity.request_id != update.originating_request_id
            || self.active_revision == 0
            || self.active_revision >= i64::MAX as u64
            || self.lifecycle_revision > i64::MAX as u64
            || !hash(&self.native_digest)
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
/// Original in-memory settlement attempt. The native wrapper retains its actual
/// writer/CoreSession separately and reacquires a short dispatch guard per call.
pub struct ArchiveWriterSettlementIntent {
    instance: Uuid,
    publication: Uuid,
    identity: RequestIdentity,
    active: ArchiveActiveTurnView,
    native_digest: String,
    seal: Vec<u8>,
}
impl ArchiveWriterSettlementIntent {
    pub fn publication_id(&self) -> Uuid {
        self.publication
    }
    pub fn active(&self) -> &ArchiveActiveTurnView {
        &self.active
    }
    fn digest(&self) -> Result<String> {
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
            "archive-native-writer-settlement/v1",
            self.instance,
            self.publication,
            &self.identity,
            &self.active.record,
            self.active.revision,
            self.active.epoch,
            self.active.lifecycle_revision,
            &self.native_digest,
        ))?)))
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/native-archive-settlement/v1\0");
        mac.update(self.digest()?.as_bytes());
        Ok(mac)
    }
}
fn capture_native(
    c: &Connection,
    key: &[u8; 32],
    writers: &DirectChatWriterKeyObservation,
    activity: &AuthenticatedAnchoredProjection,
) -> Result<String> {
    if activity.primary_key() != "project.activity.commit-head.v1"
        || activity.companion_key() != "project.activity.registry.v1"
    {
        return Err(Error::InvalidInput);
    }
    inventory::validate_direct_chat_writer_keys_in(c, key, writers)?;
    inventory::validate_anchored_projection_in(c, key, activity)?;
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        "archive-settlement-native-capture/v1",
        writers.observation_seal(),
        activity.observation_seal(),
    ))?)))
}
fn current_active(
    c: &Connection,
    key: &[u8; 32],
    identity: &RequestIdentity,
) -> Result<ArchiveActiveTurnView> {
    identity.validate()?;
    let activation = activation(c)?;
    if activation.migration.is_none() {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    if migration::bodies::migration_root_state(c, key)?
        .is_none_or(|root| root.0 != activation.epoch)
    {
        return Err(Error::IntegrityFailed);
    }
    let original = metadata_in(c, key, identity.project_id, identity.request_id)?
        .ok_or(Error::IntegrityFailed)?;
    if original.identity != *identity {
        return Err(Error::IntegrityFailed);
    }
    validate_update_origin(c, key, &original)?;
    let life_key = format!("project.lifecycle.v1.{}", identity.project_id);
    let revision = inventory::authenticated_latest_projection_in(c, &life_key)?
        .map_or(0, |p| p.result.revision);
    request_claims::active_lifecycle(
        c,
        &ProjectionGuard {
            key: life_key,
            expected_revision: revision,
        },
    )?;
    let record_key = format!(
        "{NAMESPACE}active.{}.{}",
        identity.project_id, identity.conversation_id
    );
    let proof = bound_head_in(
        c,
        key,
        &record_key,
        &InventoryOwnership::project(identity.project_id.to_string()),
    )?
    .ok_or(Error::IntegrityFailed)?;
    let record: ActiveTurnRecord = serde_json::from_value(proof.projection)?;
    record.validate()?;
    if record.project_id != identity.project_id
        || record.conversation_id != identity.conversation_id
        || record.identity.as_ref() != Some(identity)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(ArchiveActiveTurnView {
        record,
        revision: proof.result.revision,
        epoch: activation.epoch,
        lifecycle_revision: revision,
    })
}
fn original(c: &Connection, publication: Uuid) -> Result<Option<(UpdateRecord, CommitResult)>> {
    if publication.is_nil() {
        return Err(Error::InvalidInput);
    }
    let key = publication_key(publication);
    let Some(proof) = inventory::authenticated_command_projection_in(c, &key, &key)? else {
        return Ok(None);
    };
    let update: UpdateRecord = serde_json::from_value(proof.projection)?;
    let native = update
        .native_settlement
        .as_ref()
        .ok_or(Error::IdempotencyConflict)?;
    native.validate(&update)?;
    if update.format != INDEXED_RECORD_FORMAT
        || update.publication_id != publication
        || proof.ownership != protected(update.project_id).ownership
        || !hash(&update.binding_digest)
        || !hash(&update.inputs_digest)
        || !inventory::metadata_only_attribution_in(c, InventoryRecordKind::Command, &key)?
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some((update, proof.result)))
}
impl Store {
    pub fn prepare_archive_writer_settlement(
        &self,
        dispatch: &DispatchGuard<'_>,
        identity: &RequestIdentity,
        writers: &DirectChatWriterKeyObservation,
        activity: &AuthenticatedAnchoredProjection,
    ) -> Result<ArchiveWriterSettlementIntent> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let active = current_active(&tx, &self.key, identity)?;
        let mut intent = ArchiveWriterSettlementIntent {
            instance: self.archive_instance,
            publication: Uuid::new_v4(),
            identity: identity.clone(),
            active,
            native_digest: capture_native(&tx, &self.key, writers, activity)?,
            seal: vec![],
        };
        intent.seal = intent.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(intent)
    }
    /// The native caller validates its current CoreSession before this call too:
    /// an exact original retry is historical and intentionally skips callback.
    pub fn publish_archive_writer_settlement(
        &self,
        dispatch: &DispatchGuard<'_>,
        intent: &ArchiveWriterSettlementIntent,
        writers: &DirectChatWriterKeyObservation,
        activity: &AuthenticatedAnchoredProjection,
        native_settled: impl FnOnce(
            &RequestIdentity,
            &ArchiveActiveTurnView,
            &DirectChatWriterKeyObservation,
            &AuthenticatedAnchoredProjection,
        ) -> Result<()>,
    ) -> Result<ArchivePublicationReceipt> {
        self.publish_archive_writer_settlement_observed(
            dispatch,
            intent,
            writers,
            activity,
            native_settled,
            |_| Ok(()),
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(in crate::ordinary_archive) fn publish_archive_writer_settlement_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        intent: &ArchiveWriterSettlementIntent,
        writers: &DirectChatWriterKeyObservation,
        activity: &AuthenticatedAnchoredProjection,
        native_settled: impl FnOnce(
            &RequestIdentity,
            &ArchiveActiveTurnView,
            &DirectChatWriterKeyObservation,
            &AuthenticatedAnchoredProjection,
        ) -> Result<()>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchivePublicationReceipt> {
        self.dispatch_gate.validate(dispatch)?;
        if intent.instance != self.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        intent
            .mac(&self.key)?
            .verify_slice(&intent.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        let inputs_digest = intent.digest()?;
        let mut c = self.lock()?;
        let before = crate::namespace_initialization::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        if let Some((saved, receipt)) = original(&tx, intent.publication)? {
            if saved.inputs_digest != inputs_digest
                || saved
                    .native_settlement
                    .as_ref()
                    .is_none_or(|n| n.identity != intent.identity)
            {
                return Err(Error::IdempotencyConflict);
            }
            tx.commit()?;
            return Ok(ArchivePublicationReceipt {
                publication_id: intent.publication,
                receipt: CommitResult {
                    duplicate: true,
                    ..receipt
                },
            });
        }
        let active = current_active(&tx, &self.key, &intent.identity)?;
        if active.record != intent.active.record
            || active.revision != intent.active.revision
            || active.epoch != intent.active.epoch
            || active.lifecycle_revision != intent.active.lifecycle_revision
            || capture_native(&tx, &self.key, writers, activity)? != intent.native_digest
        {
            return Err(Error::IntegrityFailed);
        }
        native_settled(&intent.identity, &active, writers, activity)?;
        let project = intent.identity.project_id;
        let changes = [ArchiveRecordChange::ActiveTurn {
            expected_revision: active.revision,
            record: ActiveTurnRecord {
                identity: None,
                ..active.record.clone()
            },
        }];
        let batch = Batch::new(
            &tx,
            &self.key,
            project,
            intent.publication,
            Some(intent.identity.request_id),
            &changes,
        )?;
        if !batch.bodies.is_empty() {
            return Err(Error::IntegrityFailed);
        }
        batch.validate_heads(&tx, &self.key)?;
        index::validate_transitions(&tx, &self.key, &changes)?;
        let update = UpdateRecord {
            format: INDEXED_RECORD_FORMAT,
            publication_id: intent.publication,
            originating_request_id: intent.identity.request_id,
            project_id: project,
            binding_digest: batch.digest()?,
            inputs_digest,
            native_settlement: Some(NativeSettlementRecord {
                epoch: active.epoch,
                identity: intent.identity.clone(),
                active_revision: active.revision,
                lifecycle_revision: active.lifecycle_revision,
                native_digest: intent.native_digest.clone(),
            }),
        };
        update
            .native_settlement
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .validate(&update)?;
        let key = publication_key(intent.publication);
        let projection = serde_json::to_value(update)?;
        let events = [batch.event.clone()];
        let inventory = CommitInventory {
            primary: protected(project),
            command: protected(project),
            companions: BTreeMap::new(),
            events: vec![batch.event_attribution.clone()],
        };
        let guards = [ProjectionGuard {
            key: format!("project.lifecycle.v1.{project}"),
            expected_revision: active.lifecycle_revision,
        }];
        let parent = commit_engine::PreparedCommit::new(
            &key,
            0,
            &key,
            &projection,
            &events,
            &[],
            &guards,
            Some(&inventory),
            0,
        )?;
        let children = batch.prepared()?;
        batch.check_budget(&parent, &children, 0)?;
        let receipt = parent.apply(&tx, &self.key, &mut observer)?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        for child in &children {
            if child.apply(&tx, &self.key, &mut observer)?.duplicate {
                return Err(Error::IntegrityFailed);
            }
        }
        index::publish(&tx, &changes, &batch.binding)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        let originals: Vec<_> = std::iter::once(parent.command_id)
            .chain(children.iter().map(|child| child.command_id))
            .collect();
        self.advance_namespace_cache_after_native_batch(&c, before, &originals);
        observer(observation::CommitBoundary::Committed)?;
        Ok(ArchivePublicationReceipt {
            publication_id: intent.publication,
            receipt,
        })
    }
    /// Exact immutable settlement receipt only; never current pointer or release authority.
    pub fn read_archive_writer_settlement(
        &self,
        dispatch: &DispatchGuard<'_>,
        publication: Uuid,
    ) -> Result<Option<ArchivePublicationReceipt>> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let result = original(&tx, publication)?.map(|(_, receipt)| ArchivePublicationReceipt {
            publication_id: publication,
            receipt: CommitResult {
                duplicate: true,
                ..receipt
            },
        });
        tx.commit()?;
        Ok(result)
    }
}
