//! One bounded publication owns every primary record receipt and discovery
//! locator. A subordinate receipt is historical evidence, never Fresh.
use super::*;
#[path = "ordinary_archive_census_publication.rs"]
pub(super) mod census;
use std::collections::{BTreeMap, BTreeSet};

#[path = "ordinary_archive_authority.rs"]
mod authority;
#[path = "ordinary_archive_historical_publication.rs"]
pub(super) mod historical;
#[path = "ordinary_archive_index.rs"]
pub(super) mod index;
#[path = "ordinary_archive_project_metadata.rs"]
mod project_metadata;
pub(super) use authority::bound_head_in;
#[path = "ordinary_archive_domain_origins.rs"]
mod domain_origins;
pub use domain_origins::{
    ArchiveAuxiliaryOriginIntent, ArchiveAuxiliaryOriginReceipt, ArchiveDomainAccountingBlocker,
    ArchiveDomainAccountingRecord, ArchiveDomainAccountingVersion, ArchiveDomainBackfillPhase,
    ArchiveDomainBackfillProgress, ArchiveDomainBackfillRun, ArchiveDomainBackfillStep,
    ArchiveDomainCreateIntent, ArchiveDomainOriginBackfillIntent,
    ArchiveDomainOriginBackfillReceipt, ArchiveDomainOriginCensus, ArchiveDomainOriginScope,
    ArchiveRequestDomain,
};
#[path = "ordinary_archive_blob_intent.rs"]
pub(super) mod blob_intent;
#[path = "ordinary_archive_mutation_blob_intent.rs"]
pub(super) mod mutation_blob_intent;
#[path = "ordinary_archive_settlement.rs"]
mod settlement;
pub use settlement::ArchiveWriterSettlementIntent;

const BINDING_EVENT: &str = "ordinary.archive.publication.v1";
const METADATA_BYTES: usize = 1024 * 1024;
pub(super) const ACTIVATION_KEY: &str = "ordinary.archive.v1.activation";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Activation {
    pub(super) format: u32,
    pub(super) epoch: Uuid,
    pub(super) manifest_digest: String,
    pub(super) checkpoint_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) migration: Option<migration::ArchiveActivationAnchor>,
}
// The native activation producer remains uncalled until every consumer switches.
// Metadata alone never supplies its process-local readiness or freshness owner.
pub(super) fn activation(c: &Connection) -> Result<Activation> {
    let proof = inventory::authenticated_latest_projection_in(c, ACTIVATION_KEY)?;
    // The independent retained migration receipt fences a lost activation
    // locator/original too; absence must not reopen pre-cutover writers.
    let body = inventory::authenticated_latest_projection_in(c, migration::bodies::KEY)?;
    let retained_activation = body
        .as_ref()
        .is_some_and(|p| p.projection.get("activation").is_some_and(|v| !v.is_null()));
    let proof = proof.ok_or(if retained_activation {
        Error::IntegrityFailed
    } else {
        Error::RequestClaimArchiveUnavailable
    })?;
    let value: Activation = serde_json::from_value(proof.projection)?;
    if value.format != INDEXED_RECORD_FORMAT
        || value.epoch.is_nil()
        || !hash(&value.manifest_digest)
        || !hash(&value.checkpoint_digest)
        || (retained_activation && value.migration.is_none())
        || proof.ownership
            != (InventoryOwnership {
                application: true,
                projects: vec![],
            })
        || !inventory::metadata_only_attribution_in(
            c,
            InventoryRecordKind::Command,
            &proof.command_id,
        )?
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(value)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BoundRecord {
    key: String,
    command_id: String,
    expected_revision: u64,
    projection: Value,
    attribution: InventoryAttribution,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublicationBinding {
    format: u32,
    publication_id: Uuid,
    originating_request_id: Option<Uuid>,
    project_id: Uuid,
    records: Vec<BoundRecord>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateRecord {
    format: u32,
    publication_id: Uuid,
    originating_request_id: Uuid,
    project_id: Uuid,
    binding_digest: String,
    inputs_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_settlement: Option<settlement::NativeSettlementRecord>,
}
/// A persisted observation only. This type cannot authorize submission and
/// is deliberately distinct from RequestClaimCommit/FreshRequestClaim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivePublicationReceipt {
    pub publication_id: Uuid,
    pub receipt: CommitResult,
}
struct Child {
    record: BoundRecord,
    inventory: CommitInventory,
}
struct Batch {
    binding: PublicationBinding,
    children: Vec<Child>,
    event: NewEvent,
    event_attribution: InventoryAttribution,
    body_bytes: usize,
    bodies: Vec<BlobRef>,
}
impl Batch {
    fn new(
        c: &Connection,
        key_material: &[u8; 32],
        project: Uuid,
        publication: Uuid,
        request: Option<Uuid>,
        changes: &[ArchiveRecordChange],
    ) -> Result<Self> {
        if changes.is_empty()
            || changes.len() > MAX_PUBLICATION_RECORDS
            || [project, publication].iter().any(Uuid::is_nil)
            || request.is_some_and(|id| id.is_nil())
        {
            return Err(Error::InvalidInput);
        }
        let mut keys = BTreeSet::new();
        let mut bodies = BTreeMap::new();
        let mut children = Vec::with_capacity(changes.len());
        for (index, change) in changes.iter().enumerate() {
            change.validate()?;
            if change.project_id() != project || !keys.insert(change.key()) {
                return Err(Error::InvalidInput);
            }
            if let Some(body) = change.body() {
                if bodies
                    .insert(body.hash.clone(), body.clone())
                    .is_some_and(|old| old != *body)
                {
                    return Err(Error::IntegrityFailed);
                }
            }
            let attribution = change.attribution();
            let record = BoundRecord {
                key: change.key(),
                command_id: format!("ordinary-record:{publication}:{index}"),
                expected_revision: change.expected_revision(),
                projection: change.value()?,
                attribution: attribution.clone(),
            };
            if serde_json::to_vec(&record.projection)?.len() > METADATA_BYTES {
                return Err(Error::InvalidInput);
            }
            children.push(Child {
                record,
                inventory: CommitInventory {
                    primary: attribution.clone(),
                    command: attribution,
                    companions: BTreeMap::new(),
                    events: vec![],
                },
            });
        }
        if let Some(child) = index::catalog_head(
            c,
            key_material,
            project,
            publication,
            changes,
            children.len(),
        )? {
            if children.len() == MAX_PUBLICATION_RECORDS {
                return Err(Error::InvalidInput);
            }
            children.push(child);
        }
        if let Some(child) = index::active_head(
            c,
            key_material,
            project,
            publication,
            changes,
            children.len(),
        )? {
            if children.len() == MAX_PUBLICATION_RECORDS {
                return Err(Error::InvalidInput);
            }
            children.push(child);
        }
        let body_bytes = bodies.values().try_fold(0usize, |sum, body| {
            sum.checked_add(usize::try_from(body.size).map_err(|_| Error::InvalidInput)?)
                .filter(|size| *size <= MAX_COMMIT_BYTES)
                .ok_or(Error::InvalidInput)
        })?;
        let binding = PublicationBinding {
            format: INDEXED_RECORD_FORMAT,
            publication_id: publication,
            originating_request_id: request,
            project_id: project,
            records: children.iter().map(|child| child.record.clone()).collect(),
        };
        let payload = serde_json::to_value(&binding)?;
        if serde_json::to_vec(&payload)?.len() > METADATA_BYTES {
            return Err(Error::InvalidInput);
        }
        Ok(Self {
            event: NewEvent::new(project.to_string(), BINDING_EVENT, payload),
            event_attribution: InventoryAttribution {
                ownership: InventoryOwnership::project(project.to_string()),
                resources: bodies.values().map(InventoryResource::blob).collect(),
            },
            binding,
            children,
            body_bytes,
            bodies: bodies.into_values().collect(),
        })
    }
    fn authenticate_bodies(&self, blobs: &BlobStore) -> Result<()> {
        // Only needed for a fresh publication; historical retry remains valid
        // after authorized redaction removes project-owned content.
        for body in &self.bodies {
            blobs.get(body)?;
        }
        Ok(())
    }
    fn prepared(&self) -> Result<Vec<commit_engine::PreparedCommit<'_>>> {
        self.children
            .iter()
            .map(|child| {
                commit_engine::PreparedCommit::new(
                    &child.record.key,
                    child.record.expected_revision,
                    &child.record.command_id,
                    &child.record.projection,
                    &[],
                    &[],
                    &[],
                    Some(&child.inventory),
                    0,
                )
            })
            .collect()
    }
    fn validate_heads(&self, c: &Connection, key_material: &[u8; 32]) -> Result<()> {
        for child in &self.children {
            let proof = bound_head_in(
                c,
                key_material,
                &child.record.key,
                &child.record.attribution.ownership,
            )?;
            let actual = proof.as_ref().map_or(0, |value| value.result.revision);
            if actual != child.record.expected_revision {
                return Err(Error::GuardConflict {
                    key: child.record.key.clone(),
                    expected: child.record.expected_revision,
                    actual,
                });
            }
            if proof.is_some_and(|value| value.ownership != child.record.attribution.ownership) {
                return Err(Error::IntegrityFailed);
            }
            if c.query_row(
                "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
                [&child.record.command_id],
                |r| r.get::<_, bool>(0),
            )? {
                // A child without its complete parent publication cannot be
                // reused or mistaken for a successful partial publication.
                return Err(Error::IntegrityFailed);
            }
        }
        Ok(())
    }
    fn check_budget(
        &self,
        parent: &commit_engine::PreparedCommit<'_>,
        children: &[commit_engine::PreparedCommit<'_>],
        claim_bytes: usize,
    ) -> Result<()> {
        parent.check_batch_dependencies(&children.iter().collect::<Vec<_>>())?;
        let bytes = children
            .iter()
            .try_fold(parent.commit_bytes, |sum, child| {
                sum.checked_add(child.commit_bytes)
                    .ok_or(Error::InvalidInput)
            })?;
        if bytes
            .checked_add(claim_bytes)
            .and_then(|v| v.checked_add(self.body_bytes))
            .is_none_or(|v| v > MAX_COMMIT_BYTES)
        {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
    fn digest(&self) -> Result<String> {
        binding_digest(&self.binding)
    }
}

fn binding_digest(binding: &PublicationBinding) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(
        &canonical_value(&serde_json::json!([
            "CodeSwitchOS/ordinary-archive/publication/v1",
            binding
        ])),
    )?)))
}

fn publication_key(publication: Uuid) -> String {
    format!("{NAMESPACE}publication.{publication}")
}

impl Store {
    /// Publish the original protected Live request and every bounded primary
    /// record in one transaction. A renderer identifier is not a native intent;
    /// callers must separately consume their current-process intent capability.
    #[allow(clippy::too_many_arguments)]
    pub fn publish_fresh_archive_request(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        spec: &RequestClaimSpec,
        request: &ProtectedRequestRecord,
        changes: &[ArchiveRecordChange],
        guards: &[ProjectionGuard],
    ) -> Result<RequestClaimCommit> {
        self.publish_fresh_archive_observed(dispatch, blobs, spec, request, changes, guards, |_| {
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn publish_fresh_archive_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        spec: &RequestClaimSpec,
        request: &ProtectedRequestRecord,
        changes: &[ArchiveRecordChange],
        guards: &[ProjectionGuard],
        observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<RequestClaimCommit> {
        self.publish_fresh_archive_with_intent_observed(
            dispatch, blobs, None, spec, request, changes, guards, observer,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn publish_prepared_archive_request(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        intent: ArchiveNewRequestIntent,
        spec: &RequestClaimSpec,
        request: &ProtectedRequestRecord,
        changes: &[ArchiveRecordChange],
        guards: &[ProjectionGuard],
    ) -> Result<RequestClaimCommit> {
        self.publish_fresh_archive_with_intent_observed(
            dispatch,
            blobs,
            Some(&intent),
            spec,
            request,
            changes,
            guards,
            |_| Ok(()),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn publish_fresh_archive_with_intent_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        native_intent: Option<&ArchiveNewRequestIntent>,
        spec: &RequestClaimSpec,
        request: &ProtectedRequestRecord,
        changes: &[ArchiveRecordChange],
        guards: &[ProjectionGuard],
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<RequestClaimCommit> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        validate_live_domain_sources(changes)?;
        request.validate()?;
        if request.provenance != RequestProvenance::Live
            || request.identity
                != (RequestIdentity {
                    request_id: spec.request_id,
                    project_id: spec.project_id,
                    conversation_id: spec.conversation_id,
                    turn_id: spec.turn_id,
                    descriptor_digest: spec.descriptor_digest.clone(),
                })
        {
            return Err(Error::InvalidInput);
        }
        let key = request_key(spec.request_id);
        request_claims::validate_spec(spec, &key)?;
        let mut c = self.lock()?;
        let namespace_before = crate::namespace_initialization::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        let activated = activation(&tx)?;
        if let Some(intent) = native_intent {
            self.validate_archive_new_intent_in(&tx, intent, spec)?;
        }
        if activated.epoch != spec.epoch {
            return Err(Error::IntegrityFailed);
        }
        // Historical retry precedes body access and new record preparation.
        // Missing/redacted old content never creates a second fresh operation.
        if let request_claims::Preparation::Existing(receipt) = request_claims::prepare(
            &tx,
            &self.key,
            spec,
            &key,
            0,
            &serde_json::to_value(request)?,
        )? {
            return Ok(RequestClaimCommit::Existing { receipt });
        }
        #[cfg(not(test))]
        if activated.migration.is_none() {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        if activated.migration.is_some()
            && (native_intent.is_none()
                || self.archive_scope_blocked_in(&tx, spec.project_id, spec.conversation_id)?)
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        domain_origins::validate_fresh_format_in(&tx, changes)?;
        validate_fresh_changes(request, changes)?;
        let batch = Batch::new(
            &tx,
            &self.key,
            spec.project_id,
            spec.request_id,
            Some(spec.request_id),
            changes,
        )?;
        batch.authenticate_bodies(blobs)?;
        batch.validate_heads(&tx, &self.key)?;
        index::validate_transitions(&tx, &self.key, changes)?;
        let mut original = request.clone();
        // Never accept a caller's publication digest as an authority assertion.
        original.publication_digest = Some(batch.digest()?);
        let projection = serde_json::to_value(&original)?;
        let request_claims::Preparation::Fresh(claim) =
            request_claims::prepare(&tx, &self.key, spec, &key, 0, &projection)?
        else {
            return Err(Error::IntegrityFailed);
        };
        let events = vec![batch.event.clone(), claim.root_event()?];
        let inventory = CommitInventory {
            primary: original.attribution(),
            command: original.attribution(),
            companions: BTreeMap::new(),
            events: vec![
                batch.event_attribution.clone(),
                InventoryAttribution {
                    ownership: InventoryOwnership {
                        application: true,
                        projects: vec![],
                    },
                    resources: vec![],
                },
            ],
        };
        let mut guards = guards.to_vec();
        guards.push(spec.lifecycle_guard.clone());
        let command = spec.request_id.to_string();
        let parent = commit_engine::PreparedCommit::new(
            &key,
            0,
            &command,
            &projection,
            &events,
            &[],
            &guards,
            Some(&inventory),
            claim.additional_commit_bytes()?,
        )?;
        let children = batch.prepared()?;
        batch.check_budget(&parent, &children, claim.additional_commit_bytes()?)?;
        claim.validate(&tx, &self.key)?;
        let receipt = parent.apply(&tx, &self.key, &mut observer)?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        for child in &children {
            if child.apply(&tx, &self.key, &mut observer)?.duplicate {
                return Err(Error::IntegrityFailed);
            }
        }
        index::publish(&tx, changes, &batch.binding)?;
        claim.publish(&tx, &receipt)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        let originals: Vec<_> = std::iter::once(parent.command_id)
            .chain(children.iter().map(|child| child.command_id))
            .collect();
        self.advance_namespace_cache_after_native_batch(&c, namespace_before, &originals);
        observer(observation::CommitBoundary::Committed)?;
        Ok(claim.fresh_result(spec, receipt))
    }

    /// Read only the exact original publication receipt. A missing or damaged
    /// retained receipt is an error, never permission to publish another update.
    /// Body reads and current head guards are deliberately unnecessary for a
    /// historical lost-acknowledgment result.
    #[allow(clippy::too_many_arguments)]
    pub fn read_archive_update_receipt(
        &self,
        dispatch: &DispatchGuard<'_>,
        publication_id: Uuid,
        originating_request_id: Uuid,
        project_id: Uuid,
        changes: &[ArchiveRecordChange],
        guards: &[ProjectionGuard],
    ) -> Result<Option<ArchivePublicationReceipt>> {
        self.dispatch_gate.validate(dispatch)?;
        let digest = inputs_digest(
            project_id,
            publication_id,
            originating_request_id,
            changes,
            guards,
        )?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let original = metadata_in(&tx, &self.key, project_id, originating_request_id)?
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        validate_update_origin(&tx, &self.key, &original)?;
        activation(&tx)?;
        let receipt = update_receipt_in(
            &tx,
            publication_id,
            originating_request_id,
            project_id,
            &digest,
        )?;
        tx.commit()?;
        Ok(receipt)
    }

    /// Append an original observation to an occupied request. This API never
    /// returns Fresh, including when every updated record has a new key.
    #[allow(clippy::too_many_arguments)]
    pub fn publish_archive_update(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        publication_id: Uuid,
        originating_request_id: Uuid,
        project_id: Uuid,
        changes: &[ArchiveRecordChange],
        guards: &[ProjectionGuard],
    ) -> Result<ArchivePublicationReceipt> {
        self.publish_archive_update_observed(
            dispatch,
            blobs,
            publication_id,
            originating_request_id,
            project_id,
            changes,
            guards,
            |_| Ok(()),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn publish_archive_update_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        publication_id: Uuid,
        originating_request_id: Uuid,
        project_id: Uuid,
        changes: &[ArchiveRecordChange],
        guards: &[ProjectionGuard],
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchivePublicationReceipt> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        let inputs_digest = inputs_digest(
            project_id,
            publication_id,
            originating_request_id,
            changes,
            guards,
        )?;
        let key = publication_key(publication_id);
        let mut c = self.lock()?;
        let namespace_before = crate::namespace_initialization::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        let original = metadata_in(&tx, &self.key, project_id, originating_request_id)?
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        validate_update_origin(&tx, &self.key, &original)?;
        activation(&tx)?;
        if let Some(receipt) = update_receipt_in(
            &tx,
            publication_id,
            originating_request_id,
            project_id,
            &inputs_digest,
        )? {
            return Ok(receipt);
        }
        domain_origins::validate_update_format_in(&tx, &self.key, &original, changes)?;
        if activation(&tx)?.migration.is_some()
            && self.archive_scope_blocked_in(&tx, project_id, original.identity.conversation_id)?
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let life_key = format!("project.lifecycle.v1.{project_id}");
        let life_revision = inventory::authenticated_latest_projection_in(&tx, &life_key)?
            .map_or(0, |proof| proof.result.revision);
        let lifecycle = ProjectionGuard {
            key: life_key,
            expected_revision: life_revision,
        };
        request_claims::active_lifecycle(&tx, &lifecycle)?;
        let batch = Batch::new(
            &tx,
            &self.key,
            project_id,
            publication_id,
            Some(originating_request_id),
            changes,
        )?;
        batch.authenticate_bodies(blobs)?;
        batch.validate_heads(&tx, &self.key)?;
        validate_update_changes(&tx, &self.key, &original, changes)?;
        index::validate_transitions(&tx, &self.key, changes)?;
        let update = UpdateRecord {
            format: INDEXED_RECORD_FORMAT,
            publication_id,
            originating_request_id,
            project_id,
            binding_digest: batch.digest()?,
            inputs_digest,
            native_settlement: None,
        };
        let events = [batch.event.clone()];
        let inventory = CommitInventory {
            primary: protected(project_id),
            command: protected(project_id),
            companions: BTreeMap::new(),
            events: vec![batch.event_attribution.clone()],
        };
        let mut guards = guards.to_vec();
        guards.push(lifecycle);
        let projection = serde_json::to_value(update)?;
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
        index::publish(&tx, changes, &batch.binding)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        let originals: Vec<_> = std::iter::once(parent.command_id)
            .chain(children.iter().map(|child| child.command_id))
            .collect();
        self.advance_namespace_cache_after_native_batch(&c, namespace_before, &originals);
        observer(observation::CommitBoundary::Committed)?;
        Ok(ArchivePublicationReceipt {
            publication_id,
            receipt,
        })
    }
}

fn update_receipt_in(
    c: &Connection,
    publication_id: Uuid,
    originating_request_id: Uuid,
    project_id: Uuid,
    inputs_digest: &str,
) -> Result<Option<ArchivePublicationReceipt>> {
    let key = publication_key(publication_id);
    let Some(proof) = inventory::authenticated_command_projection_in(c, &key, &key)? else {
        return Ok(None);
    };
    let prior: UpdateRecord = serde_json::from_value(proof.projection)?;
    if proof.ownership != protected(project_id).ownership
        || prior.format != INDEXED_RECORD_FORMAT
        || prior.native_settlement.is_some()
        || prior.publication_id != publication_id
        || prior.originating_request_id != originating_request_id
        || prior.project_id != project_id
        || prior.inputs_digest != inputs_digest
        || !hash(&prior.binding_digest)
    {
        return Err(Error::IdempotencyConflict);
    }
    Ok(Some(ArchivePublicationReceipt {
        publication_id,
        receipt: CommitResult {
            duplicate: true,
            ..proof.result
        },
    }))
}

fn inputs_digest(
    project: Uuid,
    publication: Uuid,
    request: Uuid,
    changes: &[ArchiveRecordChange],
    guards: &[ProjectionGuard],
) -> Result<String> {
    if [project, publication, request].iter().any(Uuid::is_nil)
        || changes.is_empty()
        || changes.len() > MAX_PUBLICATION_RECORDS
        || guards.len() >= MAX_DEPENDENT_PROJECTIONS
    {
        return Err(Error::InvalidInput);
    }
    for change in changes {
        change.validate()?;
        if change.project_id() != project {
            return Err(Error::InvalidInput);
        }
    }
    let mut guards = guards.to_vec();
    guards.sort_by(|a, b| a.key.cmp(&b.key));
    for guard in &guards {
        validate_id(&guard.key)?;
    }
    let bytes = serde_json::to_vec(&canonical_value(&serde_json::json!([
        "CodeSwitchOS/ordinary-archive/update-input/v1",
        project,
        publication,
        request,
        changes,
        guards
    ])))?;
    if bytes.len() > METADATA_BYTES {
        return Err(Error::InvalidInput);
    }
    Ok(hex::encode(Sha256::digest(bytes)))
}

pub(super) fn validate_live_domain_sources(changes: &[ArchiveRecordChange]) -> Result<()> {
    if changes.iter().any(|change| matches!(change,ArchiveRecordChange::Domain{record,..} if record.legacy_source.is_some())) {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

fn validate_fresh_changes(
    request: &ProtectedRequestRecord,
    changes: &[ArchiveRecordChange],
) -> Result<()> {
    let mut conversation = false;
    let mut turn = false;
    let mut active = false;
    for change in changes {
        match change {
            ArchiveRecordChange::Conversation { record, .. } => {
                if record.project_id != request.identity.project_id
                    || record.conversation_id != request.identity.conversation_id
                {
                    return Err(Error::InvalidInput);
                }
                conversation = true;
            }
            ArchiveRecordChange::Turn {
                expected_revision,
                record,
            } => {
                if *expected_revision != 0 || record.closed || record.identity != request.identity {
                    return Err(Error::InvalidInput);
                }
                turn = true;
            }
            ArchiveRecordChange::ActiveTurn { record, .. } => {
                if record.identity.as_ref() != Some(&request.identity) {
                    return Err(Error::InvalidInput);
                }
                active = true;
            }
            ArchiveRecordChange::Domain { .. } => {}
        }
    }
    if !conversation || !turn || !active {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn validate_update_origin(
    c: &Connection,
    key: &[u8; 32],
    original: &ProtectedRequestRecord,
) -> Result<()> {
    match &original.provenance {
        RequestProvenance::Live if original.publication_digest.is_some() => Ok(()),
        RequestProvenance::FrozenJournal {
            manifest_digest, ..
        } if original.publication_digest.is_none() => {
            let active = activation(c)?;
            if active.migration.is_none()
                || active.manifest_digest != *manifest_digest
                || migration::bodies::migration_root_state(c, key)?
                    .is_none_or(|root| root.0 != active.epoch)
            {
                return Err(Error::IntegrityFailed);
            }
            Ok(())
        }
        _ => Err(Error::IntegrityFailed),
    }
}
fn validate_update_changes(
    c: &Connection,
    key_material: &[u8; 32],
    original: &ProtectedRequestRecord,
    changes: &[ArchiveRecordChange],
) -> Result<()> {
    for change in changes {
        if matches!(original.provenance, RequestProvenance::FrozenJournal { .. })
            && !matches!(change, ArchiveRecordChange::Domain { .. })
            && change.expected_revision() == 0
        {
            return Err(Error::IntegrityFailed);
        }
        match change {
            ArchiveRecordChange::Turn {
                expected_revision,
                record,
            } => {
                if *expected_revision == 0 || record.identity != original.identity {
                    return Err(Error::InvalidInput);
                }
            }
            ArchiveRecordChange::Conversation { record, .. } => {
                if record.project_id != original.identity.project_id
                    || record.conversation_id != original.identity.conversation_id
                {
                    return Err(Error::InvalidInput);
                }
            }
            ArchiveRecordChange::ActiveTurn { record, .. } => {
                if record.project_id != original.identity.project_id
                    || record.conversation_id != original.identity.conversation_id
                    || record
                        .identity
                        .as_ref()
                        .is_some_and(|i| i != &original.identity)
                {
                    return Err(Error::InvalidInput);
                }
                if let Some(proof) = bound_head_in(
                    c,
                    key_material,
                    &record.key(),
                    &InventoryOwnership::project(record.project_id.to_string()),
                )? {
                    let old: ActiveTurnRecord = serde_json::from_value(proof.projection)?;
                    if old.identity != record.identity && activation(c)?.migration.is_some() {
                        // Fresh append and native settlement own transitions;
                        // an ordinary update cannot clear or revive an owner.
                        return Err(Error::RequestClaimArchiveUnavailable);
                    }
                    if old
                        .identity
                        .as_ref()
                        .is_some_and(|i| i != &original.identity)
                    {
                        return Err(Error::InvalidInput);
                    }
                } else if activation(c)?.migration.is_some() {
                    return Err(Error::RequestClaimArchiveUnavailable);
                }
            }
            ArchiveRecordChange::Domain { .. } => {}
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "ordinary_archive_publication_tests.rs"]
mod tests;
