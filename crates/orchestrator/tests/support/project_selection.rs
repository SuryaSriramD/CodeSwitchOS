//! Explicit disposable-fixture driver; each page advances the same native owner.
use codeswitch_orchestrator::{
    execution::CoreSession,
    service::{
        projects::{OpenProjectRequest, ProjectOpenReceipt},
        CoordinatorService,
    },
};
pub trait ProjectSelectionFixture {
    fn open_project_fixture(
        &self,
        session: &CoreSession,
        request: &OpenProjectRequest,
    ) -> codeswitch_orchestrator::Result<ProjectOpenReceipt>;
}
impl ProjectSelectionFixture for CoordinatorService {
    fn open_project_fixture(
        &self,
        session: &CoreSession,
        request: &OpenProjectRequest,
    ) -> codeswitch_orchestrator::Result<ProjectOpenReceipt> {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let mut owner = self.prepare_project_selection(session, request, stop, deadline)?;
        while !owner.complete() {
            self.advance_project_selection(session, &mut owner)?;
        }
        self.commit_project_selection(session, &mut owner)
    }
}
