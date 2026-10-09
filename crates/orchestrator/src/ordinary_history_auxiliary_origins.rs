//! Native custody for historical auxiliary command witnesses. No saved command,
//! handoff verification or policy value supplies execution/unused-ID authority.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveAuxiliaryOriginIntent, ArchiveAuxiliaryOriginReceipt, ArchiveDomainAccountingRecord,
};
pub type OrdinaryHistoryAuxiliaryValidator = fn(&ArchiveDomainAccountingRecord) -> Result<()>;
pub struct PreparedOrdinaryHistoryAuxiliaryBackfill {
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    intent: ArchiveAuxiliaryOriginIntent,
    validate: OrdinaryHistoryAuxiliaryValidator,
}
impl PreparedOrdinaryHistoryAuxiliaryBackfill {
    pub fn project_id(&self) -> Uuid {
        self.intent.project_id()
    }
    pub fn domain_id(&self) -> Uuid {
        self.intent.domain_id()
    }
    pub fn kind(&self) -> ArchiveDomainKind {
        self.intent.kind()
    }
}
impl CoordinatorService {
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_ordinary_history_auxiliary_backfill(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        project: Uuid,
        kind: ArchiveDomainKind,
        domain: Uuid,
        validate: OrdinaryHistoryAuxiliaryValidator,
    ) -> Result<PreparedOrdinaryHistoryAuxiliaryBackfill> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let census = self
            .store
            .observe_archive_domain_origins(&gate, blobs)
            .map_err(persist)?;
        let index = census
            .records()
            .iter()
            .position(|e| {
                e.record().project_id == project
                    && e.record().kind == kind
                    && e.record().id == domain
            })
            .ok_or_else(|| invalid("The complete original auxiliary history requires recovery."))?;
        validate(&census.records()[index])?;
        let intent = self
            .store
            .prepare_archive_auxiliary_origin(&gate, blobs, census, index)
            .map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        Ok(PreparedOrdinaryHistoryAuxiliaryBackfill {
            service: Arc::clone(self),
            core: Arc::clone(session),
            blobs: Arc::clone(blobs),
            intent,
            validate,
        })
    }
    pub fn publish_ordinary_history_auxiliary_backfill(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        prepared: &PreparedOrdinaryHistoryAuxiliaryBackfill,
    ) -> Result<ArchiveAuxiliaryOriginReceipt> {
        ensure(
            std::ptr::eq(self, prepared.service.as_ref())
                && std::ptr::eq(session, prepared.core.as_ref())
                && std::ptr::eq(blobs, prepared.blobs.as_ref()),
        )?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[prepared.project_id()])?;
        let mut validation_error = None;
        let result =
            self.store
                .publish_archive_auxiliary_origin(&gate, blobs, &prepared.intent, |entry| {
                    if let Err(error) = (prepared.validate)(entry) {
                        validation_error = Some(error);
                        return Err(codeswitch_storage::Error::IntegrityFailed);
                    }
                    Ok(())
                });
        if let Some(error) = validation_error {
            return Err(error);
        }
        result.map_err(persist)
    }
    /// Exact protected receipt only, independent of private body availability.
    /// Missing/corrupt receipts are errors, not permission to reuse their IDs.
    pub fn ordinary_history_auxiliary_origin_receipt(
        &self,
        session: &CoreSession,
        project: Uuid,
        kind: ArchiveDomainKind,
        domain: Uuid,
    ) -> Result<ArchiveAuxiliaryOriginReceipt> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let receipt = self
            .store
            .read_archive_auxiliary_origin(&gate, project, kind, domain)
            .map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        Ok(receipt)
    }
}
