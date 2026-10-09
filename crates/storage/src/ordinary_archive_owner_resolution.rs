//! Native-only reconciliation of an original ownership quarantine. The callback
//! classifies exact captured evidence after its same-transaction recheck; no
//! serialized decision, source phase, or missing companion proves settlement.
use super::*;
use crate::{AuthenticatedAnchoredProjection, DirectChatWriterKeyObservation};

pub enum ArchiveOwnershipDecision {
    Settled,
    OneOriginalOwner(Uuid),
    BlockedInConversation,
    Unknown,
}
/// Historical result metadata, never a lease, release, or fresh-admission token.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ArchiveOwnershipOutcome {
    Settled,
    OneOriginalOwner { request_id: Uuid },
    BlockedInConversation,
    Unknown,
}
impl ArchiveOwnershipOutcome {
    fn resolved(&self) -> bool {
        matches!(self, Self::Settled | Self::OneOriginalOwner { .. })
    }
    fn request(&self) -> Option<Uuid> {
        match self {
            Self::OneOriginalOwner { request_id } => Some(*request_id),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveQuarantineResolutionState {
    pub publication_id: Uuid,
    pub outcome: ArchiveOwnershipOutcome,
    pub native_observation_digest: String,
}
impl ArchiveQuarantineResolutionState {
    pub(super) fn validate(&self) -> Result<()> {
        if !hash(&self.native_observation_digest)
            || self.publication_id.is_nil()
            || self.outcome.request().is_some_and(|id| id.is_nil())
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::ordinary_archive::migration::bodies) struct ResolutionRecord {
    format: u32,
    original_quarantine: Uuid,
    inputs_digest: String,
    project_id: Uuid,
    conversation_id: Uuid,
    state: ArchiveQuarantineResolutionState,
}
impl ResolutionRecord {
    pub(in crate::ordinary_archive::migration::bodies) fn validate(
        &self,
        record: &BodyCheckpoint,
    ) -> Result<()> {
        self.state.validate()?;
        if self.format != 1
            || self.original_quarantine.is_nil()
            || !hash(&self.inputs_digest)
            || self.project_id.is_nil()
            || self.conversation_id.is_nil()
            || self.state.publication_id != record.publication_id
            || record.quarantine.is_some()
            || record
                .validation
                .as_ref()
                .is_none_or(|v| !v.sources_complete)
            || record
                .accounting
                .as_ref()
                .is_none_or(|a| !a.progress.complete)
            || record.project_id != self.state.outcome.resolved().then_some(self.project_id)
            || record.originating_request_id != self.state.outcome.request()
            || record.binding_digest.is_some() != self.state.outcome.resolved()
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
/// Native-generated in-memory intent retaining exact captured-input identity.
/// It cannot be reconstructed after restart and creates no execution authority.
pub struct ArchiveOwnershipResolutionIntent {
    publication: Uuid,
    inputs_digest: String,
    seal: Vec<u8>,
}
impl ArchiveOwnershipResolutionIntent {
    pub fn publication_id(&self) -> Uuid {
        self.publication
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/ordinary-archive/ownership-intent/v1\0");
        mac.update(&serde_json::to_vec(&(
            self.publication,
            &self.inputs_digest,
        ))?);
        Ok(mac)
    }
}
#[derive(Debug)]
pub struct ArchiveOwnershipResolutionReceipt {
    pub publication: ArchivePublicationReceipt,
    pub original_quarantine: Uuid,
    pub outcome: ArchiveOwnershipOutcome,
}
pub(super) fn native_digest(
    writers: &DirectChatWriterKeyObservation,
    activity: Option<&AuthenticatedAnchoredProjection>,
) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        "ordinary-archive-native-owner-snapshot/v1",
        writers.observation_seal(),
        activity.map(AuthenticatedAnchoredProjection::observation_seal),
    ))?)))
}
fn inputs_digest(
    coverage: &ArchiveConversationCoverage,
    writers: &DirectChatWriterKeyObservation,
    activity: Option<&AuthenticatedAnchoredProjection>,
) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        "ordinary-archive-native-ownership-inputs/v1",
        coverage.observation_seal(),
        writers.observation_seal(),
        activity.map(AuthenticatedAnchoredProjection::observation_seal),
    ))?)))
}
fn validate_inputs(
    c: &Connection,
    key: &[u8; 32],
    coverage: &ArchiveConversationCoverage,
    writers: &DirectChatWriterKeyObservation,
    activity: Option<&AuthenticatedAnchoredProjection>,
) -> Result<()> {
    coverage::validate_in(c, key, coverage)?;
    inventory::validate_direct_chat_writer_keys_in(c, key, writers)?;
    if let Some(activity) = activity {
        if activity.primary_key() != "project.activity.commit-head.v1"
            || activity.companion_key() != "project.activity.registry.v1"
        {
            return Err(Error::InvalidInput);
        }
        inventory::validate_anchored_projection_in(c, key, activity)?;
    }
    // Once activated, migration must never overwrite a live control pointer.
    if inventory::authenticated_latest_projection_in(c, "ordinary.archive.v1.activation")?.is_some()
    {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    Ok(())
}
pub(super) fn active_lifecycle(c: &Connection, project: Uuid) -> Result<()> {
    let key = format!("project.lifecycle.v1.{project}");
    let revision =
        inventory::authenticated_latest_projection_in(c, &key)?.map_or(0, |p| p.result.revision);
    request_claims::active_lifecycle(
        c,
        &ProjectionGuard {
            key,
            expected_revision: revision,
        },
    )
}
fn ledger(
    c: &Connection,
    key: &[u8; 32],
    pages: &Pages<'_>,
    accounting: &Accounting,
    publication: Uuid,
) -> Result<ArchiveQuarantineAccountingRecord> {
    let Some(EntryValue::Quarantine(value)) = pages.get(
        &accounting.ledger,
        TreeKind::Quarantines,
        &publication.to_string(),
    )?
    else {
        return Err(Error::IntegrityFailed);
    };
    let (proof, original) = original(c, key, publication)?.ok_or(Error::IntegrityFailed)?;
    if value.original_publication != publication
        || proof.result.revision != value.original_revision
        || original.quarantine != Some(ArchiveBodyQuarantine::OwnerEvidenceRequired)
        || value.reason != ArchiveBodyQuarantine::OwnerEvidenceRequired
        || value.item_digest != original.item_digest
        || value.source_digest
            != source_digest(original.source.as_ref().ok_or(Error::IntegrityFailed)?)?
    {
        return Err(Error::IntegrityFailed);
    }
    validate_ledger_resolution(c, key, &value)?;
    Ok(value)
}
pub(super) fn validate_ledger_resolution(
    c: &Connection,
    key: &[u8; 32],
    value: &ArchiveQuarantineAccountingRecord,
) -> Result<()> {
    if let Some(state) = &value.latest_resolution {
        let (_, record) = original(c, key, state.publication_id)?.ok_or(Error::IntegrityFailed)?;
        let resolution = record.resolution.ok_or(Error::IntegrityFailed)?;
        if resolution.original_quarantine != value.original_publication
            || resolution.state != *state
            || value.scope
                != outcome_scope(
                    &resolution.state.outcome,
                    resolution.project_id,
                    resolution.conversation_id,
                )
        {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(())
}
fn outcome_scope(
    outcome: &ArchiveOwnershipOutcome,
    project: Uuid,
    conversation: Uuid,
) -> ArchiveBlockerScope {
    if matches!(outcome, ArchiveOwnershipOutcome::Unknown) {
        ArchiveBlockerScope::Application
    } else {
        ArchiveBlockerScope::Conversation {
            project_id: project,
            conversation_id: conversation,
        }
    }
}
fn receipt(
    proof: AuthenticatedCommandProjection,
    record: BodyCheckpoint,
    duplicate: bool,
) -> Result<ArchiveOwnershipResolutionReceipt> {
    let resolution = record.resolution.ok_or(Error::IntegrityFailed)?;
    let mut result = proof.result;
    result.duplicate = duplicate;
    Ok(ArchiveOwnershipResolutionReceipt {
        publication: ArchivePublicationReceipt {
            publication_id: record.publication_id,
            receipt: result,
        },
        original_quarantine: resolution.original_quarantine,
        outcome: resolution.state.outcome,
    })
}
impl Store {
    /// Prepares a native attempt without writes. Source evidence remains the
    /// original complete scan; retained commitments and all native captures are
    /// rechecked again atomically at publication.
    pub fn prepare_archive_ownership_resolution(
        &self,
        dispatch: &DispatchGuard<'_>,
        coverage: &ArchiveConversationCoverage,
        writers: &DirectChatWriterKeyObservation,
        activity: Option<&AuthenticatedAnchoredProjection>,
    ) -> Result<ArchiveOwnershipResolutionIntent> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        validate_inputs(&tx, &self.key, coverage, writers, activity)?;
        active_lifecycle(&tx, coverage.project_id())?;
        let head = head(&tx, &self.key)?;
        let accounting = head
            .record
            .accounting
            .as_ref()
            .filter(|a| a.progress.complete)
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        let pages = Pages::new(
            &tx,
            head.freeze.manifest.epoch,
            &accounting.progress.manifest_digest,
        );
        ledger(
            &tx,
            &self.key,
            &pages,
            accounting,
            coverage.original_quarantine_publication(),
        )?;
        let mut intent = ArchiveOwnershipResolutionIntent {
            publication: Uuid::new_v4(),
            inputs_digest: inputs_digest(coverage, writers, activity)?,
            seal: vec![],
        };
        intent.seal = intent.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(intent)
    }
    /// Native callback only: do not call Store recursively while this transaction
    /// is held. It must classify the captured originals, never a UI/display enum.
    pub fn resolve_archive_owner_quarantine(
        &self,
        dispatch: &DispatchGuard<'_>,
        intent: &ArchiveOwnershipResolutionIntent,
        coverage: &ArchiveConversationCoverage,
        writers: &DirectChatWriterKeyObservation,
        activity: Option<&AuthenticatedAnchoredProjection>,
        classify: impl FnOnce(
            &ArchiveConversationCoverage,
            &DirectChatWriterKeyObservation,
            Option<&AuthenticatedAnchoredProjection>,
        ) -> Result<ArchiveOwnershipDecision>,
    ) -> Result<ArchiveOwnershipResolutionReceipt> {
        self.resolve_archive_owner_quarantine_observed(
            dispatch,
            intent,
            coverage,
            writers,
            activity,
            classify,
            |_| Ok(()),
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve_archive_owner_quarantine_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        intent: &ArchiveOwnershipResolutionIntent,
        coverage: &ArchiveConversationCoverage,
        writers: &DirectChatWriterKeyObservation,
        activity: Option<&AuthenticatedAnchoredProjection>,
        classify: impl FnOnce(
            &ArchiveConversationCoverage,
            &DirectChatWriterKeyObservation,
            Option<&AuthenticatedAnchoredProjection>,
        ) -> Result<ArchiveOwnershipDecision>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveOwnershipResolutionReceipt> {
        self.dispatch_gate.validate(dispatch)?;
        intent
            .mac(&self.key)?
            .verify_slice(&intent.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        if intent.inputs_digest != inputs_digest(coverage, writers, activity)? {
            return Err(Error::IntegrityFailed);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        if let Some((proof, record)) = original(&tx, &self.key, intent.publication)? {
            let resolution = record.resolution.as_ref().ok_or(Error::IntegrityFailed)?;
            if resolution.inputs_digest != intent.inputs_digest
                || resolution.original_quarantine != coverage.original_quarantine_publication()
            {
                return Err(Error::IdempotencyConflict);
            }
            return receipt(proof, record, true);
        }
        validate_inputs(&tx, &self.key, coverage, writers, activity)?;
        active_lifecycle(&tx, coverage.project_id())?;
        let AccountingHead {
            freeze,
            revision,
            identity_revision,
            identity,
            mut record,
        } = head(&tx, &self.key)?;
        let mut accounting = record
            .accounting
            .clone()
            .filter(|a| a.progress.complete)
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        if accounting.progress.manifest_digest != coverage.manifest_digest() {
            return Err(Error::IntegrityFailed);
        }
        let mut pages = Pages::new(
            &tx,
            freeze.manifest.epoch,
            &accounting.progress.manifest_digest,
        );
        let mut value = ledger(
            &tx,
            &self.key,
            &pages,
            &accounting,
            coverage.original_quarantine_publication(),
        )?;
        let outcome = match classify(coverage, writers, activity)? {
            ArchiveOwnershipDecision::Settled => ArchiveOwnershipOutcome::Settled,
            ArchiveOwnershipDecision::OneOriginalOwner(request_id) => {
                ArchiveOwnershipOutcome::OneOriginalOwner { request_id }
            }
            ArchiveOwnershipDecision::BlockedInConversation => {
                ArchiveOwnershipOutcome::BlockedInConversation
            }
            ArchiveOwnershipDecision::Unknown => ArchiveOwnershipOutcome::Unknown,
        };
        if activity.is_none() && !matches!(outcome, ArchiveOwnershipOutcome::Unknown) {
            return Err(Error::IntegrityFailed);
        }
        let active_identity = if let Some(request) = outcome.request() {
            let original = coverage
                .requests()
                .iter()
                .find(|p| p.identity.request_id == request)
                .ok_or(Error::IntegrityFailed)?;
            let id = &original.identity;
            if id.project_id != coverage.project_id()
                || id.conversation_id != coverage.conversation_id()
            {
                return Err(Error::IntegrityFailed);
            }
            historical_identity(&tx, &self.key, id)?;
            Some(id.clone())
        } else {
            None
        };
        let state = ArchiveQuarantineResolutionState {
            publication_id: intent.publication,
            outcome: outcome.clone(),
            native_observation_digest: native_digest(writers, activity)?,
        };
        state.validate()?;
        if value
            .latest_resolution
            .as_ref()
            .is_none_or(|v| !v.outcome.resolved())
        {
            for scope in value.scope.keys() {
                let prior = count(&pages, &accounting.scopes, &scope)?;
                accounting.scopes = pages.set(
                    &accounting.scopes,
                    TreeKind::Scopes,
                    scope,
                    EntryValue::Count(prior.checked_sub(1).ok_or(Error::IntegrityFailed)?),
                )?;
            }
        }
        value.scope = outcome_scope(&outcome, coverage.project_id(), coverage.conversation_id());
        value.latest_resolution = Some(state.clone());
        if !outcome.resolved() {
            for scope in value.scope.keys() {
                let prior = count(&pages, &accounting.scopes, &scope)?;
                accounting.scopes = pages.set(
                    &accounting.scopes,
                    TreeKind::Scopes,
                    scope,
                    EntryValue::Count(prior.checked_add(1).ok_or(Error::InvalidInput)?),
                )?;
            }
        }
        accounting.ledger = pages.set(
            &accounting.ledger,
            TreeKind::Quarantines,
            value.original_publication.to_string(),
            EntryValue::Quarantine(value),
        )?;
        let mut changes = vec![];
        let batch = if outcome.resolved() {
            let mut change = ArchiveRecordChange::ActiveTurn {
                expected_revision: 0,
                record: ActiveTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: coverage.project_id(),
                    conversation_id: coverage.conversation_id(),
                    identity: active_identity,
                },
            };
            let prior = expected_revision(&tx, &self.key, &change)?;
            if let ArchiveRecordChange::ActiveTurn {
                expected_revision, ..
            } = &mut change
            {
                *expected_revision = prior;
            }
            changes.push(change);
            HistoricalBatch::active(
                &tx,
                &self.key,
                intent.publication,
                coverage.project_id(),
                outcome.request(),
                &changes,
            )?
        } else {
            HistoricalBatch::empty()
        };
        let batch = batch.with_metadata(pages.records()?)?;
        let (_, root, _) =
            request_claims::historical_root_state(&tx, &self.key)?.ok_or(Error::IntegrityFailed)?;
        let root_revision = root.checked_add(1).ok_or(Error::InvalidInput)?;
        let claim = request_claims::prepare_historical_checkpoint(
            &tx,
            &self.key,
            freeze.manifest.epoch,
            intent.publication,
        )?;
        record.publication_id = intent.publication;
        record.root_revision = root_revision;
        record.item_ordinal = 0;
        record.item_digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
            "ordinary-owner-resolution-item/v1",
            coverage.original_quarantine_publication(),
        ))?));
        record.mapping_digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
            "ordinary-owner-resolution-decision/v1",
            &outcome,
            &intent.inputs_digest,
        ))?));
        record.project_id = outcome.resolved().then_some(coverage.project_id());
        record.originating_request_id = outcome.request();
        record.binding_digest = batch.digest()?;
        record.quarantine = None;
        record.accounting = Some(accounting);
        record.resolution = Some(ResolutionRecord {
            format: 1,
            original_quarantine: coverage.original_quarantine_publication(),
            inputs_digest: intent.inputs_digest.clone(),
            project_id: coverage.project_id(),
            conversation_id: coverage.conversation_id(),
            state,
        });
        record
            .resolution
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .validate(&record)?;
        record
            .accounting
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .validate(&record)?;
        record.mac = hex::encode(checkpoint_mac(&self.key, &record)?.finalize().into_bytes());
        let identity_value = identities::body_checkpoint_value(
            &self.key,
            identity,
            root_revision,
            intent.publication,
            revision.checked_add(1).ok_or(Error::InvalidInput)?,
        )?;
        let result = batch.apply(
            &tx,
            &self.key,
            intent.publication,
            revision,
            &serde_json::to_value(&record)?,
            identity_revision,
            &identity_value,
            &changes,
            &claim,
            &mut observer,
        )?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(ArchiveOwnershipResolutionReceipt {
            publication: ArchivePublicationReceipt {
                publication_id: intent.publication,
                receipt: result,
            },
            original_quarantine: coverage.original_quarantine_publication(),
            outcome,
        })
    }
    /// An exact original result is historical even if the live owner later changes.
    pub fn read_archive_ownership_resolution(
        &self,
        dispatch: &DispatchGuard<'_>,
        publication: Uuid,
    ) -> Result<Option<ArchiveOwnershipResolutionReceipt>> {
        self.dispatch_gate.validate(dispatch)?;
        if publication.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = original(&tx, &self.key, publication)?
            .map(|(proof, record)| receipt(proof, record, true))
            .transpose()?;
        tx.commit()?;
        Ok(value)
    }
}

#[path = "ordinary_archive_blocker_controls.rs"]
mod control_census;
pub(in crate::ordinary_archive) use control_census::capture_blocker_controls;
