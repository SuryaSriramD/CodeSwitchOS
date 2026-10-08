//! Native Git jobs retain application ownership independently of renderer futures.
use super::{DesktopRuntime, DesktopState};
use codeswitch_orchestrator::{
    execution::CoreSession, service::CoordinatorService, source_control::*,
};
use std::sync::{Arc, Mutex};
use uuid::Uuid;
#[cfg(test)]
#[path = "source_control_owner_tests.rs"]
mod owner_tests;
#[path = "source_control_owner.rs"]
mod owners;
use tauri::State;

struct Backend {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    _lock: crate::application_lock::ApplicationLockLease,
}
fn backend(runtime: &Arc<Mutex<DesktopRuntime>>) -> Result<Backend, String> {
    let runtime = runtime
        .lock()
        .map_err(|_| "Source control is unavailable")?;
    Ok(Backend {
        service: Arc::clone(&runtime.service),
        session: Arc::clone(&runtime.execution_session),
        _lock: runtime
            ._application_lock
            .try_clone()
            .map_err(|_| "Application ownership could not be retained")?,
    })
}
#[tauri::command]
pub async fn get_source_control_status(
    state: State<'_, DesktopState>,
    request: ScmScope,
) -> Result<ScmStatus, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let owner = backend(&runtime)?;
        owner
            .service
            .source_control_status(&owner.session, &request)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "Git inspection was interrupted".to_string())?
}
#[tauri::command]
pub async fn get_source_control_diff(
    state: State<'_, DesktopState>,
    request: ScmDiffRequest,
) -> Result<ScmDiff, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let owner = backend(&runtime)?;
        owner
            .service
            .source_control_diff(&owner.session, &request)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "Git diff inspection was interrupted".to_string())?
}
#[tauri::command]
pub async fn start_source_control_operation(
    state: State<'_, DesktopState>,
    request: ScmOperationRequest,
) -> Result<ScmOperation, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || start_owned(backend(&runtime)?, request))
        .await
        .map_err(|_| {
            "Git start reply was interrupted. Poll the original request ID; do not start it again."
                .to_string()
        })?
}
fn start_owned(owner: Backend, request: ScmOperationRequest) -> Result<ScmOperation, String> {
    start_with_registry(owner, request, owners::registry())
}
fn start_with_registry(
    owner: Backend,
    request: ScmOperationRequest,
    registry: owners::Registry,
) -> Result<ScmOperation, String> {
    let token = match owners::admit(&registry, request.request_id) {
        owners::Admission::New(token) => token,
        owners::Admission::Full => {
            return owner
                .service
                .reject_source_control_capacity(&owner.session, &request)
                .map_err(|error| error.to_string())
        }
        owners::Admission::Existing => {
            return owner
                .service
                .source_control_existing_request(&owner.session, &request)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| {
                    "The first Git owner is still preparing. Poll its exact request.".to_string()
                })
        }
    };
    let prepared = owner
        .service
        .prepare_source_control_operation(&owner.session, &request)
        .map_err(|error| error.to_string())?;
    if let Some(work) = prepared.work {
        // Capture the descriptor explicitly: closure field capture must not drop
        // application ownership when the initial IPC response completes.
        std::thread::Builder::new()
            .name("codeswitch-source-control".into())
            .spawn(move || {
                let _application_lock = owner._lock;
                if let Ok(completion) = owner
                    .service
                    .observe_source_control_completion(&owner.session, work)
                {
                    // Retain before attempting persistence; errors and lost Store
                    // acknowledgments never erase the original native outcome.
                    let _ = token.complete(completion, |completion| {
                        owner
                            .service
                            .persist_source_control_completion(&owner.session, completion)
                            .map_err(|error| error.to_string())
                    });
                }
            })
            .map_err(|_| {
                "Git owner could not start. Inspect this request's saved operation before retrying."
                    .to_string()
            })?;
    }
    Ok(prepared.operation)
}
#[tauri::command]
pub async fn get_source_control_operation(
    state: State<'_, DesktopState>,
    request: ScmOperationLookup,
) -> Result<Option<ScmOperation>, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let owner = backend(&runtime)?;
        inspect_owned(&owner, &request, &owners::registry())
    })
    .await
    .map_err(|_| "Git operation status could not be read".to_string())?
}
fn inspect_owned(
    owner: &Backend,
    request: &ScmOperationLookup,
    registry: &owners::Registry,
) -> Result<Option<ScmOperation>, String> {
    let ended = owners::inspect(
        registry,
        request.request_id,
        |completion| {
            owner
                .service
                .reconcile_source_control_completion(&owner.session, request, completion)
                .map_err(|error| error.to_string())
        },
        || {
            owner
                .service
                .source_control_owner_ended(&owner.session, request)
                .map_err(|error| error.to_string())
        },
    )?;
    let operation = owner
        .service
        .source_control_operation(&owner.session, request)
        .map_err(|e| e.to_string())?;
    if ended
        && operation
            .as_ref()
            .is_some_and(|value| value.phase == ScmOperationPhase::Unknown)
    {
        return owner
            .service
            .reconcile_source_control_operation(&owner.session, request)
            .map(Some)
            .map_err(|e| e.to_string());
    }
    Ok(operation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_orchestrator::{Actor, Command, Operation};
    use codeswitch_storage::Store;
    use codeswitch_workspace::source_control::ScmAction;
    use fs2::FileExt;
    use std::{
        os::unix::fs::PermissionsExt,
        path::Path,
        time::{Duration, Instant},
    };

    #[test]
    fn detached_git_owner_retains_application_lock_and_exact_request_after_reply() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let repo = git2::Repository::init(&root).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Native Git fixture").unwrap();
        config
            .set_str("user.email", "fixture@example.invalid")
            .unwrap();
        config.set_bool("commit.gpgsign", false).unwrap();
        std::fs::write(root.join("a.txt"), "fixture\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("a.txt")).unwrap();
        index.write().unwrap();
        let marker = dir.path().join("hook-started");
        let hook = root.join(".git/hooks/pre-commit");
        std::fs::write(
            &hook,
            format!("#!/bin/sh\n: > '{}'\nsleep 1\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700)).unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(dir.path().join("store.db"), &[88; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let project = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Native Git fixture".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let scope = ScmScope {
            expected_project_id: project.project.unwrap().id.parse().unwrap(),
            expected_project_revision: project.revision,
            repository_id: "original".into(),
        };
        let status = service.source_control_status(&session, &scope).unwrap();
        let request = ScmOperationRequest {
            scope: ScmScope {
                repository_id: status.repository_id,
                ..scope
            },
            request_id: Uuid::new_v4(),
            state_token: status.git.state_token,
            action: ScmAction::Commit {
                message: "Native detached owner fixture".into(),
            },
        };
        let lock_path = dir.path().join("application.lock");
        let lock = std::fs::File::create(&lock_path).unwrap();
        lock.try_lock_exclusive().unwrap();
        let registry = Arc::new(Mutex::new(owners::Owners::default()));
        let reply = start_with_registry(
            Backend {
                service: Arc::clone(&service),
                session: Arc::clone(&session),
                _lock: lock.into(),
            },
            request.clone(),
            Arc::clone(&registry),
        )
        .unwrap();
        assert_eq!(reply.phase, ScmOperationPhase::Running);
        let deadline = Instant::now() + Duration::from_secs(8);
        while !marker.exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let contender = std::fs::File::open(&lock_path).unwrap();
        assert!(contender.try_lock_exclusive().is_err());
        let lookup = ScmOperationLookup {
            scope: request.scope.clone(),
            request_id: request.request_id,
        };
        loop {
            let view = service
                .source_control_operation(&session, &lookup)
                .unwrap()
                .unwrap();
            if view.phase == ScmOperationPhase::Succeeded {
                break;
            }
            assert!(Instant::now() < deadline, "{view:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
        while owners::contains(&registry, request.request_id) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(contender.try_lock_exclusive().is_ok());
        assert!(service
            .prepare_source_control_operation(&session, &request)
            .unwrap()
            .work
            .is_none());
        assert_eq!(
            repo.head()
                .unwrap()
                .peel_to_commit()
                .unwrap()
                .parent_count(),
            0
        );
    }
}
