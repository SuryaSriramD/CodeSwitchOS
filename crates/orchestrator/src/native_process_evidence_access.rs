//! Content read scope only. Original negative controls and receipt publication
//! use their retained owners; this module creates no process or replay grant.
use crate::{
    execution::CoreSession,
    project_lifecycle::{active_project_fence, ActiveProjectFence},
    service::CoordinatorService,
    working_copy, Error, Result,
};
use uuid::Uuid;
pub(crate) struct ReadScope {
    core: u64,
    catalog: u64,
    project: u64,
    lifecycle: ActiveProjectFence,
}
impl ReadScope {
    pub(crate) fn generation(&self) -> u64 {
        self.lifecycle.generation
    }
}
/// Caller retains its original Store dispatch guard through read and recheck.
pub(crate) fn read(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<ReadScope> {
    let core = working_copy::check_session(service, session)?;
    let catalog = service.project_catalog(session)?;
    if project.is_nil() || !catalog.projects.iter().any(|p| p.id == project.to_string()) {
        return Err(Error::Permission(
            "This project is no longer available.".into(),
        ));
    }
    Ok(ReadScope {
        core,
        catalog: catalog.revision,
        project: catalog.project_revision,
        lifecycle: active_project_fence(&service.store, project)?,
    })
}
pub(crate) fn revalidate(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    previous: &ReadScope,
) -> Result<()> {
    let current = read(service, session, project)?;
    if current.core != previous.core
        || current.catalog != previous.catalog
        || current.project != previous.project
        || current.lifecycle.generation != previous.lifecycle.generation
        || current.lifecycle.projection_guard != previous.lifecycle.projection_guard
    {
        return Err(Error::Permission(
            "Native process history access changed during this read.".into(),
        ));
    }
    Ok(())
}
