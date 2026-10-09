//! Completion of one fixed synchronous editor save. This proof says nothing
//! about terminal/agent owners sharing the folder, or crash-time file durability.
use super::*;
use crate::native_activity::resources::Resources;

pub(crate) struct NativeEditorCompletion {
    _no_git_launches: codeswitch_workspace::source_control::NoGitLaunches,
    original: Uuid,
    resources: Arc<Resources>,
}
impl NativeEditorCompletion {
    pub(crate) fn matches(&self, original: Uuid, resources: &Arc<Resources>) -> bool {
        self.original == original && Arc::ptr_eq(&self.resources, resources)
    }
}

pub(super) fn perform(
    mut activity: workbench::Original,
    request: SaveRequest,
) -> Result<FileView, String> {
    match observe(&mut activity, request) {
        Ok((view, Some(completion))) => {
            activity.settle_editor(completion)?;
            Ok(view)
        }
        Ok((view, None)) => {
            activity.returned()?;
            Ok(view)
        }
        Err(error) => {
            activity.returned()?;
            Err(error)
        }
    }
}

fn observe(
    activity: &mut workbench::Original,
    request: SaveRequest,
) -> Result<(FileView, Option<NativeEditorCompletion>), String> {
    if request.content.len() > FILE_LIMIT {
        return Err("File exceeds the editor size limit".into());
    }
    activity.claim_synchronous(
        Family::FileSave,
        request.scope.expected_project_id,
        &(
            &request.scope,
            &request.path,
            &request.expected_version,
            version(&request.content),
        ),
    )?;
    let launches = codeswitch_workspace::source_control::GitLaunchObservation::begin();
    let backend = Backend::from_activity(activity.resources())?;
    let scope = request.scope.clone();
    let view = backend.write(&scope, |root| {
        // The fixed callback owns every descriptor/temporary cleanup locally.
        // It cannot detach work, launch a child or return an open writer. All
        // these locals have dropped before save_file returns this owned DTO.
        save_file(root, request).map_err(codeswitch_orchestrator::Error::InvalidState)
    })?;
    // with_working_copy_file_write held the exact Core/lifecycle/physical copy
    // gate throughout the callback. A later lifecycle change cannot make this
    // finished synchronous call outstanding again, or grant another call.
    Ok((
        view,
        launches
            .finish()
            .map(|no_git_launches| NativeEditorCompletion {
                _no_git_launches: no_git_launches,
                original: activity.id(),
                resources: Arc::clone(activity.resources()),
            }),
    ))
}

#[cfg(test)]
#[path = "ide_editor_completion_tests.rs"]
mod tests;
