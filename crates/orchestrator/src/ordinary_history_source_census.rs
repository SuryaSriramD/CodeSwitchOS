//! Actual retained source-page operation. Neither a page nor this owner can
//! supply the missing complete global census/qualified archive activation.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveSourceCensusProgress, ArchiveSourceCensusRun, ArchiveSourceCensusStep,
};
use std::sync::Arc;
pub struct OrdinaryHistorySourceCensus {
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    run: ArchiveSourceCensusRun,
}
impl OrdinaryHistorySourceCensus {
    pub fn progress(&self) -> &ArchiveSourceCensusProgress {
        self.run.progress()
    }
    pub fn step(&mut self) -> Result<ArchiveSourceCensusStep> {
        let service = Arc::clone(&self.service);
        let dispatch = service.store.dispatch_guard().map_err(persist)?;
        let project = self.run.progress().project_id;
        service.ordinary_history_scope(&self.core, &[project])?;
        let result = service.store.step_archive_source_census_with_blobs(
            &dispatch,
            &mut self.run,
            &self.blobs,
        );
        service.ordinary_history_scope(&self.core, &[project])?;
        result.map_err(persist)
    }
}
impl CoordinatorService {
    pub fn open_ordinary_history_source_census(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        project: Uuid,
    ) -> Result<OrdinaryHistorySourceCensus> {
        let dispatch = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let run = self
            .store
            .open_archive_source_census(&dispatch, project)
            .map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        Ok(OrdinaryHistorySourceCensus {
            service: Arc::clone(self),
            core: Arc::clone(session),
            blobs: Arc::clone(blobs),
            run,
        })
    }
    /// Revalidate one exact cold source/original-chain run under a new native owner.
    /// Saved progress is not continuation authority and later census stages
    /// remain unavailable until their complete range revalidation is wired.
    pub fn reopen_ordinary_history_source_census(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        project: Uuid,
        epoch: Uuid,
        original_run: Uuid,
    ) -> Result<OrdinaryHistorySourceCensus> {
        let dispatch = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let run = self
            .store
            .reopen_archive_source_census_for_core(
                &dispatch,
                project,
                epoch,
                original_run,
                session.instance(),
                session.generation(),
            )
            .map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        Ok(OrdinaryHistorySourceCensus {
            service: Arc::clone(self),
            core: Arc::clone(session),
            blobs: Arc::clone(blobs),
            run,
        })
    }
    pub fn inspect_ordinary_history_source_census(
        &self,
        session: &CoreSession,
        project: Uuid,
        epoch: Uuid,
        run: Uuid,
    ) -> Result<ArchiveSourceCensusProgress> {
        let dispatch = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let result = self
            .store
            .inspect_archive_source_census(&dispatch, project, epoch, run);
        self.ordinary_history_scope(session, &[project])?;
        result.map_err(persist)
    }
}
