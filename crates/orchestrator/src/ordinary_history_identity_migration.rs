//! Application-wide historical occupancy under the original native Core owner.
//! Deleted project identities remain occupied; these writes grant no project use.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveIdentityMigrationRun, ArchiveIdentityRunPhase, ArchiveIdentityRunStep,
};
use std::sync::Arc;

pub struct OrdinaryHistoryIdentityMigration {
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    run: ArchiveIdentityMigrationRun,
}
impl OrdinaryHistoryIdentityMigration {
    pub fn epoch(&self) -> Uuid {
        self.run.epoch()
    }
    pub fn manifest_digest(&self) -> &str {
        self.run.manifest_digest()
    }
    pub fn phase(&self) -> ArchiveIdentityRunPhase {
        self.run.phase()
    }
    /// Existing original only. The caller supplies neither source bytes nor a
    /// replacement service/Core. Completion remains identity coverage alone.
    pub fn step(&mut self) -> Result<ArchiveIdentityRunStep> {
        let service = Arc::clone(&self.service);
        let gate = service.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(&service, &self.core)?;
        let result = service
            .store
            .step_archive_identity_migration_run(&gate, &mut self.run);
        working_copy::check_session(&service, &self.core)?;
        result.map_err(persist)
    }
}
impl CoordinatorService {
    pub fn open_ordinary_history_identity_migration(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
    ) -> Result<OrdinaryHistoryIdentityMigration> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        let run = self
            .store
            .open_archive_identity_migration_run(&gate)
            .map_err(persist)?;
        working_copy::check_session(self, session)?;
        Ok(OrdinaryHistoryIdentityMigration {
            service: Arc::clone(self),
            core: Arc::clone(session),
            run,
        })
    }
}
