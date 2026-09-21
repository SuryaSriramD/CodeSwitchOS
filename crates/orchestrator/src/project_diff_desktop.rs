//! Read-only broker for the registered original project. Renderer input cannot
//! select a filesystem root or supply a path for an individual file read.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    service::{CoordinatorService, PROJECTION_KEY},
    AppSnapshot, Error, Project, Result,
};
use codeswitch_workspace::{ProjectDiffInspection, ProjectFileDiff};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectDiffRequest {
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectFileDiffRequest {
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
    pub inspection_digest: String,
    pub entry_id: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDiffView {
    pub project_id: Uuid,
    pub project_revision: u64,
    pub observed_at: String,
    pub inspection: ProjectDiffInspection,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileDiffView {
    pub project_id: Uuid,
    pub project_revision: u64,
    pub file: ProjectFileDiff,
}
impl CoordinatorService {
    pub fn project_diff(
        &self,
        session: &CoreSession,
        request: &ProjectDiffRequest,
    ) -> Result<ProjectDiffView> {
        let project = self.diff_project(session, request)?;
        let inspection = codeswitch_workspace::inspect_project_diff(Path::new(&project.root_path))
            .map_err(diff_error)?;
        if self.diff_project(session, request)?.root_path != project.root_path {
            return Err(Error::Permission(
                "Registered project changed during inspection".into(),
            ));
        }
        Ok(ProjectDiffView {
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            observed_at: chrono::Utc::now().to_rfc3339(),
            inspection,
        })
    }
    pub fn project_file_diff(
        &self,
        session: &CoreSession,
        request: &ProjectFileDiffRequest,
    ) -> Result<ProjectFileDiffView> {
        let expected = ProjectDiffRequest {
            expected_project_id: request.expected_project_id,
            expected_project_revision: request.expected_project_revision,
        };
        let project = self.diff_project(session, &expected)?;
        let file = codeswitch_workspace::inspect_project_file_diff(
            Path::new(&project.root_path),
            &request.inspection_digest,
            &request.entry_id,
        )
        .map_err(diff_error)?;
        if self.diff_project(session, &expected)?.root_path != project.root_path {
            return Err(Error::Permission(
                "Registered project changed during inspection".into(),
            ));
        }
        Ok(ProjectFileDiffView {
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            file,
        })
    }
    fn diff_project(&self, session: &CoreSession, request: &ProjectDiffRequest) -> Result<Project> {
        let core = ExecutionAuthority::new(&self.store).snapshot()?;
        if core.core_instance != Some(session.instance())
            || core.core_generation != session.generation()
        {
            return Err(Error::Permission(
                "Core session changed; refresh the project".into(),
            ));
        }
        let record = self
            .store
            .load_projection(PROJECTION_KEY)
            .map_err(|_| Error::Persistence("Project selection could not be read".into()))?
            .ok_or_else(|| Error::InvalidState("Open a local Git project first".into()))?;
        #[derive(Deserialize)]
        struct Stored {
            snapshot: AppSnapshot,
        }
        let state: Stored = serde_json::from_value(record.value)
            .map_err(|_| Error::Persistence("Project selection is invalid".into()))?;
        if state.snapshot.revision != record.revision {
            return Err(Error::Persistence(
                "Project selection revision is inconsistent".into(),
            ));
        }
        if record.revision != request.expected_project_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_project_revision,
                actual: record.revision,
            });
        }
        state
            .snapshot
            .project
            .filter(|p| {
                p.id == request.expected_project_id.to_string()
                    && Path::new(&p.root_path).is_absolute()
            })
            .ok_or_else(|| Error::Permission("The registered current project changed".into()))
    }
}
fn diff_error(error: codeswitch_workspace::Error) -> Error {
    use codeswitch_workspace::Error as W;
    match error {
        W::SourceChanged=>Error::InvalidState("Project contents changed during inspection. Refresh the changed-file list.".into()),
        W::SizeLimit=>Error::InvalidState("Project inspection exceeded its fixed path, content, or metadata limits.".into()),
        W::Unsupported(_)|W::UnsafePath(_)=>Error::InvalidState("This repository layout or path is unsupported. Use a standard checkout with safe UTF-8 paths, local metadata, and a version 2 or 3 index.".into()),
        _=>Error::InvalidState("Project diff is unavailable because repository data could not be safely verified.".into()),
    }
}
