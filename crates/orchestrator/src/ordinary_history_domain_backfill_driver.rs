//! Retained native operation for a bounded historical origin pass. It never
//! acquires a fresh inference capability or enables archive activation.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveDomainBackfillProgress, ArchiveDomainBackfillRun, ArchiveDomainBackfillStep,
};
pub struct OrdinaryHistoryDomainBackfillRun {
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    run: ArchiveDomainBackfillRun,
    validate: OrdinaryHistoryDomainBackfillValidator,
    validate_auxiliary: Option<super::super::OrdinaryHistoryAuxiliaryValidator>,
}
impl OrdinaryHistoryDomainBackfillRun {
    pub fn progress(&self) -> &ArchiveDomainBackfillProgress {
        self.run.progress()
    }
    /// No caller-supplied backend or recreated owner is accepted on a retry.
    pub fn step(&mut self) -> Result<ArchiveDomainBackfillStep> {
        let service = Arc::clone(&self.service);
        let gate = service.store.dispatch_guard().map_err(persist)?;
        service.ordinary_history_scope(&self.core, &[self.run.progress().project_id])?;
        let result = service.store.step_archive_domain_backfill_with_auxiliary(
            &gate,
            &self.blobs,
            &mut self.run,
            |entry, identity, target, writers, activity| {
                // Failed original association/DTO checks remain explicit blocked
                // records. They never silently count as witnessed or settled.
                Ok(
                    domain_origin_native_run(identity, writers, activity, &self.core)
                        .and_then(|native| {
                            (self.validate)(&OrdinaryHistoryDomainBackfillSource {
                                domain: entry,
                                original: identity,
                                target,
                                native,
                            })
                        })
                        .is_ok(),
                )
            },
            |entry| {
                Ok(self
                    .validate_auxiliary
                    .is_some_and(|validate| validate(entry).is_ok()))
            },
        );
        service.ordinary_history_scope(&self.core, &[self.run.progress().project_id])?;
        result.map_err(persist)
    }
}
impl CoordinatorService {
    /// Resume uses a new authenticated frozen census, not a serialized live
    /// cursor. Existing fixed witnesses remain the durable completed set.
    pub fn open_ordinary_history_domain_backfill_run(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        project: Uuid,
        validate: OrdinaryHistoryDomainBackfillValidator,
    ) -> Result<OrdinaryHistoryDomainBackfillRun> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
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
        let run = self
            .store
            .open_archive_domain_backfill_run(&gate, blobs, project, writers, activity)
            .map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        Ok(OrdinaryHistoryDomainBackfillRun {
            service: Arc::clone(self),
            core: Arc::clone(session),
            blobs: Arc::clone(blobs),
            run,
            validate,
            validate_auxiliary: None,
        })
    }
    /// Complete typed historical pass. Still no activation or unused command API.
    pub fn open_ordinary_history_domain_backfill_with_auxiliary(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        project: Uuid,
        validate: OrdinaryHistoryDomainBackfillValidator,
        validate_auxiliary: super::super::OrdinaryHistoryAuxiliaryValidator,
    ) -> Result<OrdinaryHistoryDomainBackfillRun> {
        let mut run =
            self.open_ordinary_history_domain_backfill_run(session, blobs, project, validate)?;
        run.validate_auxiliary = Some(validate_auxiliary);
        Ok(run)
    }
    /// Exact protected historical receipt remains readable without its private
    /// source body. Missing evidence returns recovery, never permission to create.
    pub fn ordinary_history_domain_backfill_receipt(
        &self,
        session: &CoreSession,
        identity: &RequestIdentity,
        target: OrdinaryHistoryRequestDomain,
    ) -> Result<ArchiveRecordRead<ArchiveDomainOriginBackfillReceipt>> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[identity.project_id])?;
        target.locator(identity)?;
        let target = match target {
            OrdinaryHistoryRequestDomain::SourceSettlement => {
                ArchiveRequestDomain::SourceSettlement
            }
            OrdinaryHistoryRequestDomain::ParallelProposal { native_request_id } => {
                ArchiveRequestDomain::ParallelProposal { native_request_id }
            }
        };
        let receipt = self
            .store
            .read_archive_domain_origin_backfill_receipt(&gate, identity, &target)
            .map_err(persist)?;
        self.ordinary_history_scope(session, &[identity.project_id])?;
        Ok(receipt)
    }
}
