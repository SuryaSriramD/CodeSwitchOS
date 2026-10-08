//! Current native custody around source-owned origin backfill. Actual desktop
//! DTO validation is a retained pure function, never a renderer verdict.
use super::*;
use crate::execution::direct_chat::history_ownership::domain_origin_native_run;
pub use crate::execution::direct_chat::history_ownership::DomainOriginNativeRun;
use codeswitch_storage::ordinary_archive::{
    ArchiveDomainAccountingRecord, ArchiveDomainOriginBackfillIntent,
    ArchiveDomainOriginBackfillReceipt, ArchiveRequestDomain,
};

pub struct OrdinaryHistoryDomainBackfillSource<'a> {
    pub domain: &'a ArchiveDomainAccountingRecord,
    pub original: &'a RequestIdentity,
    pub target: &'a ArchiveRequestDomain,
    pub native: DomainOriginNativeRun,
}
pub type OrdinaryHistoryDomainBackfillValidator =
    for<'a> fn(&OrdinaryHistoryDomainBackfillSource<'a>) -> Result<()>;
/// Original in-process recipe. Native desktop custody additionally retains its
/// continuously-held application locks; neither an ID nor receipt recreates it.
pub struct PreparedOrdinaryHistoryDomainBackfill {
    service: Arc<CoordinatorService>,
    blobs: Arc<BlobStore>,
    core: Arc<CoreSession>,
    intent: ArchiveDomainOriginBackfillIntent,
    validate: OrdinaryHistoryDomainBackfillValidator,
}
impl PreparedOrdinaryHistoryDomainBackfill {
    pub fn original_identity(&self) -> &RequestIdentity {
        self.intent.identity()
    }
    pub fn kind(&self) -> ArchiveDomainKind {
        self.intent.kind()
    }
    pub fn domain_id(&self) -> Uuid {
        self.intent.domain_id()
    }
}
impl CoordinatorService {
    /// Complete frozen storage accounting is retained, but only the selected
    /// already-existing domain is witnessed. Other blockers remain unresolved.
    pub fn prepare_ordinary_history_domain_backfill(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        project: Uuid,
        domain: Uuid,
        target: OrdinaryHistoryRequestDomain,
        validate: OrdinaryHistoryDomainBackfillValidator,
    ) -> Result<PreparedOrdinaryHistoryDomainBackfill> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let census = self
            .store
            .observe_archive_domain_origins(&gate, blobs)
            .map_err(persist)?;
        let kind = match &target {
            OrdinaryHistoryRequestDomain::SourceSettlement => ArchiveDomainKind::SourceSettlement,
            OrdinaryHistoryRequestDomain::ParallelProposal { .. } => {
                ArchiveDomainKind::ParallelProposal
            }
        };
        let index = census
            .records()
            .iter()
            .position(|entry| {
                entry.record().project_id == project
                    && entry.record().kind == kind
                    && entry.record().id == domain
            })
            .ok_or_else(|| {
                invalid("The original domain source is unavailable; no origin was created.")
            })?;
        let entry = &census.records()[index];
        let identity = &entry
            .original()
            .ok_or_else(|| invalid("The original request association is unproven."))?
            .identity;
        ensure(target.locator(identity)? == (kind, domain))?;
        let target = match target {
            OrdinaryHistoryRequestDomain::SourceSettlement => {
                ArchiveRequestDomain::SourceSettlement
            }
            OrdinaryHistoryRequestDomain::ParallelProposal { native_request_id } => {
                ArchiveRequestDomain::ParallelProposal { native_request_id }
            }
        };
        let writers = self
            .store
            .observe_direct_chat_writer_keys(&gate)
            .map_err(persist)?;
        let activity = self
            .store
            .authenticated_projection_from_latest_primary_with_dispatch(
                &gate,
                "project.activity.commit-head.v1",
                "project.activity.registry.v1",
            )
            .map_err(persist)?;
        let native = domain_origin_native_run(identity, &writers, &activity, session)?;
        validate(&OrdinaryHistoryDomainBackfillSource {
            domain: entry,
            original: identity,
            target: &target,
            native,
        })?;
        let intent = self
            .store
            .prepare_archive_domain_origin_backfill(
                &gate, blobs, census, index, target, writers, activity,
            )
            .map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        Ok(PreparedOrdinaryHistoryDomainBackfill {
            service: Arc::clone(self),
            blobs: Arc::clone(blobs),
            core: Arc::clone(session),
            intent,
            validate,
        })
    }
    pub fn publish_ordinary_history_domain_backfill(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        prepared: &PreparedOrdinaryHistoryDomainBackfill,
    ) -> Result<ArchiveDomainOriginBackfillReceipt> {
        ensure(
            std::ptr::eq(self, prepared.service.as_ref())
                && std::ptr::eq(blobs, prepared.blobs.as_ref())
                && std::ptr::eq(session, prepared.core.as_ref()),
        )?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[prepared.original_identity().project_id])?;
        let mut native_error = None;
        let result = self.store.publish_archive_domain_origin_backfill(
            &gate,
            blobs,
            &prepared.intent,
            |entry, identity, target, writers, activity| {
                let checked = domain_origin_native_run(identity, writers, activity, session)
                    .and_then(|native| {
                        (prepared.validate)(&OrdinaryHistoryDomainBackfillSource {
                            domain: entry,
                            original: identity,
                            target,
                            native,
                        })
                    });
                if let Err(error) = checked {
                    native_error = Some(error);
                    return Err(codeswitch_storage::Error::IntegrityFailed);
                }
                Ok(())
            },
        );
        if let Some(error) = native_error {
            return Err(error);
        }
        result.map_err(persist)
    }
}

#[cfg(test)]
#[path = "ordinary_history_domain_backfill_tests.rs"]
mod tests;

#[path = "ordinary_history_domain_backfill_driver.rs"]
mod driver;
pub use driver::OrdinaryHistoryDomainBackfillRun;
