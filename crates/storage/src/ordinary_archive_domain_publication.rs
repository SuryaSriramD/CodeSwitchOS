//! First-domain publication only. The complete format4 origin-accounting
//! producer is intentionally not implemented here; no public constructor can
//! manufacture its native scope from a receipt, path or serialized ready flag.
use super::*;
use hmac::{Hmac, Mac};
const WRITER_FORMAT: i64 = 4;
const ACCOUNTING_KEY: &str = "ordinary.archive.v1.domain-origin-accounting";
const MAX_NATIVE_DOMAIN_BODY: usize = 1024 * 1024;

/// Native scope issued only after complete origin accounting. No Clone, Serde,
/// public constructor, or restoration from saved metadata. The future issuer
/// must authenticate coverage; this module only rechecks that exact capture.
pub struct ArchiveDomainOriginScope {
    instance: Uuid,
    original: ProtectedRequestRecord,
    target: ArchiveRequestDomain,
    epoch: Uuid,
    activation: AuthenticatedLatestProjection,
    accounting: AuthenticatedCommandProjection,
    lifecycle: ProjectionGuard,
    seal: Vec<u8>,
}
impl ArchiveDomainOriginScope {
    fn binding(&self) -> Result<Value> {
        let (kind, id, full) = self.target.source(&self.original.identity)?;
        Ok(serde_json::json!([
            self.instance,
            self.original,
            kind,
            id,
            full,
            self.epoch,
            self.activation.command_id,
            self.activation.projection,
            self.activation.result,
            self.activation.ownership,
            self.accounting.projection,
            self.accounting.result,
            self.accounting.ownership,
            self.lifecycle,
        ]))
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/ordinary-archive/domain-native-scope/v1\0");
        mac.update(&serde_json::to_vec(&self.binding()?)?);
        Ok(mac)
    }
    fn verify_instance(&self, store: &Store) -> Result<()> {
        if self.instance != store.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        self.mac(&store.key)?
            .verify_slice(&self.seal)
            .map_err(|_| Error::IntegrityFailed)
    }
    fn recheck(&self, c: &Connection, key: &[u8; 32]) -> Result<()> {
        let format: i64 = c.query_row(
            "SELECT version FROM storage_format_versions WHERE format='direct_chat_journal'",
            [],
            |r| r.get(0),
        )?;
        if format != WRITER_FORMAT || activation(c)?.epoch != self.epoch {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let activation = inventory::authenticated_latest_projection_in(c, ACTIVATION_KEY)?
            .ok_or(Error::IntegrityFailed)?;
        if activation.command_id != self.activation.command_id
            || activation.projection != self.activation.projection
            || activation.result != self.activation.result
            || activation.ownership != self.activation.ownership
        {
            return Err(Error::IntegrityFailed);
        }
        let owner = InventoryOwnership {
            application: true,
            projects: vec![],
        };
        let accounting = fixed_current(c, ACCOUNTING_KEY, &owner)?.ok_or(Error::IntegrityFailed)?;
        if accounting.projection != self.accounting.projection
            || accounting.result != self.accounting.result
            || accounting.ownership != self.accounting.ownership
        {
            return Err(Error::IntegrityFailed);
        }
        if metadata_in(
            c,
            key,
            self.original.identity.project_id,
            self.original.identity.request_id,
        )?
        .as_ref()
            != Some(&self.original)
        {
            return Err(Error::IntegrityFailed);
        }
        request_claims::active_lifecycle(c, &self.lifecycle)
    }
}

/// One frozen native recipe, not a renderer command or a request claim. The
/// original UUID is minted exactly once; uncertain retries use this same owner.
pub struct ArchiveDomainCreateIntent {
    scope: ArchiveDomainOriginScope,
    body: Vec<u8>,
    batch: Batch,
    origin: PreparedDomainOrigin,
    inputs_digest: String,
    seal: Vec<u8>,
}
impl ArchiveDomainCreateIntent {
    pub fn publication_id(&self) -> Uuid {
        self.batch.binding.publication_id
    }
    pub fn original_identity(&self) -> &RequestIdentity {
        &self.scope.original.identity
    }
    pub fn domain_id(&self) -> Uuid {
        self.origin.origin.domain_id
    }
    pub fn retained_body_bytes(&self) -> usize {
        self.body.len()
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/ordinary-archive/domain-create-intent/v1\0");
        mac.update(&serde_json::to_vec(&serde_json::json!([
            self.scope.binding()?,
            self.batch.binding,
            self.origin.origin,
            self.origin.source,
            self.inputs_digest,
            hex::encode(Sha256::digest(&self.body)),
            self.body.len(),
        ]))?);
        Ok(mac)
    }
    fn authenticate(&self, store: &Store) -> Result<()> {
        self.scope.verify_instance(store)?;
        self.mac(&store.key)?
            .verify_slice(&self.seal)
            .map_err(|_| Error::IntegrityFailed)
    }
    fn parent(&self) -> UpdateRecord {
        UpdateRecord {
            format: INDEXED_RECORD_FORMAT,
            publication_id: self.publication_id(),
            originating_request_id: self.original_identity().request_id,
            project_id: self.original_identity().project_id,
            binding_digest: self.origin.origin.publication_digest.clone(),
            inputs_digest: self.inputs_digest.clone(),
            native_settlement: None,
        }
    }
    fn recover(&self, c: &Connection) -> Result<Option<ArchivePublicationReceipt>> {
        let original = self.origin.recover_original(c)?;
        let name = publication_key(self.publication_id());
        let parent = inventory::authenticated_command_projection_in(c, &name, &name)?;
        match (original, parent) {
            (None, None) => {
                // A mutable parent without its original cannot be a fresh UUID.
                if inventory::authenticated_latest_projection_in(c, &name)?.is_some() {
                    return Err(Error::IntegrityFailed);
                }
                Ok(None)
            }
            (Some(_), Some(parent)) => {
                let value: UpdateRecord = serde_json::from_value(parent.projection)?;
                if value != self.parent()
                    || parent.ownership != protected(self.original_identity().project_id).ownership
                {
                    return Err(Error::IdempotencyConflict);
                }
                Ok(Some(ArchivePublicationReceipt {
                    publication_id: self.publication_id(),
                    receipt: CommitResult {
                        duplicate: true,
                        ..parent.result
                    },
                }))
            }
            _ => Err(Error::IntegrityFailed),
        }
    }
}
impl Store {
    /// Requires the original opaque format4 scope from the eventual complete
    /// native accounting producer. There is deliberately no such public issuer
    /// in this slice. Preparing/staging data never creates inference authority.
    pub fn prepare_archive_request_domain(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        scope: ArchiveDomainOriginScope,
        exact_body: &[u8],
    ) -> Result<ArchiveDomainCreateIntent> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        scope.verify_instance(self)?;
        if exact_body.is_empty()
            || exact_body.len() > MAX_NATIVE_DOMAIN_BODY
            || !serde_json::from_slice::<Value>(exact_body)?.is_object()
        {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        scope.recheck(&tx, &self.key)?;
        let identity = &scope.original.identity;
        if activation(&tx)?.migration.is_some()
            && self.archive_scope_blocked_in(&tx, identity.project_id, identity.conversation_id)?
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let (kind, id, _) = scope.target.source(identity)?;
        let record = ArchiveDomainRecord {
            format: INDEXED_RECORD_FORMAT,
            kind,
            project_id: identity.project_id,
            id,
            body: BlobRef {
                hash: hex::encode(Sha256::digest(exact_body)),
                size: exact_body.len() as u64,
            },
            legacy_source: None,
        };
        let batch = Batch::new(
            &tx,
            &self.key,
            identity.project_id,
            Uuid::new_v4(),
            Some(identity.request_id),
            &[ArchiveRecordChange::Domain {
                expected_revision: 0,
                record,
            }],
        )?;
        let origin = prepare_native(&tx, &self.key, &scope.original, &scope.target, &batch)?;
        if origin.lifecycle != scope.lifecycle || origin.origin.epoch != scope.epoch {
            return Err(Error::IntegrityFailed);
        }
        // Different from ordinary update-input/v1, so its generic receipt path
        // cannot reinterpret this first-domain recipe as a normal update.
        let inputs_digest = digest(
            "CodeSwitchOS/ordinary-archive/domain-create-input/v1",
            &serde_json::json!([
                scope.binding()?,
                origin.origin,
                origin.source,
                batch.binding
            ]),
        )?;
        let mut intent = ArchiveDomainCreateIntent {
            scope,
            body: exact_body.to_vec(),
            batch,
            origin,
            inputs_digest,
            seal: vec![],
        };
        intent.seal = intent.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(intent)
    }
    /// Exact original receipt recovery precedes source/body reads and staging.
    /// First effect publishes the parent/domain/source/origin in one transaction;
    /// it never reserves a request or yields Fresh, dispatch or writer release.
    pub fn publish_archive_request_domain(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        intent: &ArchiveDomainCreateIntent,
    ) -> Result<ArchivePublicationReceipt> {
        self.publish_archive_request_domain_observed(dispatch, blobs, intent, |_| Ok(()))
    }
    fn publish_archive_request_domain_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        intent: &ArchiveDomainCreateIntent,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchivePublicationReceipt> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        intent.authenticate(self)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(receipt) = intent.recover(&tx)? {
            return Ok(receipt);
        }
        observer(observation::CommitBoundary::TransactionOpened)?;
        intent.scope.recheck(&tx, &self.key)?;
        if activation(&tx)?.migration.is_some()
            && self.archive_scope_blocked_in(
                &tx,
                intent.original_identity().project_id,
                intent.original_identity().conversation_id,
            )?
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        if !matches!(
            read_in(
                &tx,
                &self.key,
                intent.original_identity(),
                &intent.scope.target
            )?,
            DomainOriginRead::Vacant
        ) {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let fresh = prepare_native(
            &tx,
            &self.key,
            &intent.scope.original,
            &intent.scope.target,
            &intent.batch,
        )?;
        if fresh.origin != intent.origin.origin
            || fresh.source != intent.origin.source
            || fresh.lifecycle != intent.origin.lifecycle
        {
            return Err(Error::IntegrityFailed);
        }
        let domain: ArchiveDomainRecord =
            serde_json::from_value(intent.batch.binding.records[0].projection.clone())?;
        intent.batch.validate_heads(&tx, &self.key)?;
        let key = publication_key(intent.publication_id());
        let value = serde_json::to_value(intent.parent())?;
        let events = [intent.batch.event.clone()];
        let owner = protected(intent.original_identity().project_id);
        let inventory = CommitInventory {
            primary: owner.clone(),
            command: owner,
            companions: BTreeMap::new(),
            events: vec![intent.batch.event_attribution.clone()],
        };
        let parent = commit_engine::PreparedCommit::new(
            &key,
            0,
            &key,
            &value,
            &events,
            &[],
            std::slice::from_ref(&intent.scope.lifecycle),
            Some(&inventory),
            0,
        )?;
        let children = intent.batch.prepared()?;
        let origin_writes = intent
            .origin
            .writes
            .iter()
            .map(OwnedOriginWrite::prepared)
            .collect::<Result<Vec<_>>>()?;
        parent.check_batch_dependencies(
            &children
                .iter()
                .chain(origin_writes.iter())
                .collect::<Vec<_>>(),
        )?;
        intent
            .batch
            .check_budget(&parent, &children, intent.origin.commit_bytes()?)?;
        if blobs.put(&intent.body)? != domain.body {
            return Err(Error::IntegrityFailed);
        }
        intent.batch.authenticate_bodies(blobs)?;
        let receipt = parent.apply(&tx, &self.key, &mut observer)?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        for child in &children {
            if child.apply(&tx, &self.key, &mut observer)?.duplicate {
                return Err(Error::IntegrityFailed);
            }
        }
        if intent
            .origin
            .apply_in(&tx, &self.key, &mut observer)?
            .duplicate
        {
            return Err(Error::IntegrityFailed);
        }
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(ArchivePublicationReceipt {
            publication_id: intent.publication_id(),
            receipt,
        })
    }
}
#[cfg(test)]
#[path = "ordinary_archive_domain_publication_tests.rs"]
mod tests;
