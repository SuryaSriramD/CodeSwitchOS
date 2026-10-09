//! Finish one synchronous original-status poll, never the original Git work.
//! The fixed path reads/authenticates retained records and may save original
//! completion or read-only findings. It cannot create work or replay Git.
use super::*;
use crate::native_activity::resources::Resources;

pub(crate) struct NativeScmRecoveryCompletion {
    _no_git_launches: codeswitch_workspace::source_control::NoGitLaunches,
    original: Uuid,
    resources: Arc<Resources>,
}
impl NativeScmRecoveryCompletion {
    pub(crate) fn matches(&self, original: Uuid, resources: &Arc<Resources>) -> bool {
        self.original == original && Arc::ptr_eq(&self.resources, resources)
    }
}

pub(super) fn perform(
    mut activity: workbench::Original,
    request: ScmOperationLookup,
    registry: owners::Registry,
) -> Result<Option<ScmOperation>, String> {
    match observe(&mut activity, &request, &registry) {
        Ok((operation, Some(completion))) => {
            activity.settle_scm_recovery(completion)?;
            Ok(operation)
        }
        Ok((operation, None)) => {
            activity.returned()?;
            Ok(operation)
        }
        Err(error) => {
            activity.returned()?;
            Err(error)
        }
    }
}

fn observe(
    activity: &mut workbench::Original,
    request: &ScmOperationLookup,
    registry: &owners::Registry,
) -> Result<(Option<ScmOperation>, Option<NativeScmRecoveryCompletion>), String> {
    activity.claim_synchronous(
        Family::ScmRecovery,
        request.scope.expected_project_id,
        &("recover", request),
    )?;
    // Cover the entire fixed call, including catalog/Core checks, original
    // registry reconciliation and the final immutable receipt read. A future
    // Git probe added anywhere below conservatively withholds retirement.
    let launches = codeswitch_workspace::source_control::GitLaunchObservation::begin();
    let owner = activity_backend(activity.resources())?;
    let Some(operation) = inspect_owned(&owner, request, registry)? else {
        // Missing history is not evidence that the original was unused. Keep
        // even this poll held instead of manufacturing an absence proof.
        return Ok((None, None));
    };
    if operation.request_id != request.request_id
        || operation.project_id != request.scope.expected_project_id
        || operation.repository_id != request.scope.repository_id
        || owner
            .service
            .source_control_operation(&owner.session, request)
            .map_err(|e| e.to_string())?
            .as_ref()
            != Some(&operation)
    {
        return Err("Original Git status changed during recovery inspection".into());
    }
    // All fixed call-local file/Store guards have returned here. No child or
    // detached task is created by this adapter. The registry may still own an
    // unrelated asynchronous Git operation; no property of it is asserted.
    let completion = launches
        .finish()
        .map(|no_git_launches| NativeScmRecoveryCompletion {
            _no_git_launches: no_git_launches,
            original: activity.id(),
            resources: Arc::clone(activity.resources()),
        });
    Ok((Some(operation), completion))
}

#[cfg(test)]
#[path = "source_control_recovery_completion_tests.rs"]
mod tests;
