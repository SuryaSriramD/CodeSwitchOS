use super::*;
use codeswitch_workspace::source_control::ScmWorkingCopy;
use std::{collections::BTreeSet, path::Path};

pub(super) fn project(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &ScmScope,
) -> Result<crate::Project> {
    current(&service.store, session)?;
    if scope.expected_project_id.is_nil()
        || scope.repository_id.is_empty()
        || scope.repository_id.len() > 256
    {
        return Err(invalid());
    }
    let state = service.snapshot()?;
    let project = state
        .project
        .ok_or_else(|| Error::InvalidState("Open a local Git project first.".into()))?;
    if state.revision != scope.expected_project_revision
        || project.id != scope.expected_project_id.to_string()
    {
        return Err(Error::Permission(
            "The selected project changed. Refresh source control.".into(),
        ));
    }
    Ok(project)
}

pub(super) trait Reader {
    fn process_free(&self) -> bool;
    fn open(&self, path: &Path) -> codeswitch_workspace::source_control::ScmResult<GitRepository>;
    fn list_working_copies(
        &self,
        repository: &GitRepository,
    ) -> codeswitch_workspace::source_control::ScmResult<Vec<ScmWorkingCopy>>;
    fn verify_copy(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        binding: &crate::working_copy::WorkingCopyBinding,
    ) -> Result<std::path::PathBuf>;
}
impl Reader for GitEngine {
    fn process_free(&self) -> bool {
        false
    }
    fn open(&self, path: &Path) -> codeswitch_workspace::source_control::ScmResult<GitRepository> {
        self.open(path)
    }
    fn list_working_copies(
        &self,
        repository: &GitRepository,
    ) -> codeswitch_workspace::source_control::ScmResult<Vec<ScmWorkingCopy>> {
        self.list_working_copies(repository)
    }
    fn verify_copy(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        binding: &crate::working_copy::WorkingCopyBinding,
    ) -> Result<std::path::PathBuf> {
        service.verify_working_copy(session, binding)
    }
}
impl Reader for codeswitch_workspace::source_control::NativeGitRead {
    fn process_free(&self) -> bool {
        true
    }
    fn open(&self, path: &Path) -> codeswitch_workspace::source_control::ScmResult<GitRepository> {
        self.open(path)
    }
    fn list_working_copies(
        &self,
        repository: &GitRepository,
    ) -> codeswitch_workspace::source_control::ScmResult<Vec<ScmWorkingCopy>> {
        self.list_working_copies(repository)
    }
    fn verify_copy(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        binding: &crate::working_copy::WorkingCopyBinding,
    ) -> Result<std::path::PathBuf> {
        service.verify_working_copy_process_free(session, binding)
    }
}

pub(super) fn resolve(
    service: &CoordinatorService,
    session: &CoreSession,
    engine: &impl Reader,
    project: &crate::Project,
    scope: &ScmScope,
) -> Result<(GitRepository, Vec<ScmWorkingCopy>)> {
    let original = engine
        .open(Path::new(&project.root_path))
        .map_err(git_error)?;
    let mut copies = engine.list_working_copies(&original).map_err(git_error)?;
    for copy in &mut copies {
        if copy.path == original.root().to_string_lossy() {
            copy.working_copy_id = Some("original".into());
            copy.kind = "original".into();
            copy.name = "Original project".into();
        } else {
            copy.working_copy_id = Some(copy.id.clone());
            copy.kind = "worktree".into();
        }
    }
    let managed = if engine.process_free() {
        service.managed_agent_copies_process_free(session, scope.expected_project_id)?
    } else {
        service.managed_agent_copies(session, scope.expected_project_id)?
    };
    for record in managed {
        if record.state != "ready" {
            continue;
        }
        let Some(binding) = record.binding else {
            continue;
        };
        // The encrypted application catalog and current physical identity, not
        // renderer paths, establish that this independent repository belongs here.
        let Ok(root) = engine.verify_copy(service, session, &binding) else {
            continue;
        };
        let repo = engine.open(&root).map_err(git_error)?;
        if copies.iter().any(|copy| copy.id == repo.id()) {
            continue;
        }
        copies.push(ScmWorkingCopy {
            id: repo.id().into(),
            working_copy_id: Some(binding.working_copy_id.clone()),
            name: format!(
                "Agent copy {}",
                binding
                    .working_copy_id
                    .trim_start_matches("agent:")
                    .chars()
                    .take(8)
                    .collect::<String>()
            ),
            path: root.to_string_lossy().into_owned(),
            kind: "agent".into(),
            writable: false,
            blocked_reason: None,
        });
    }
    let allocations =
        crate::workspace_lifecycle::WorkspaceLifecycleService::new(&service.store).snapshot()?;
    for (id, allocation) in allocations.allocations {
        if allocation.binding.project_id != scope.expected_project_id.to_string() {
            continue;
        }
        let path = allocation
            .workspace_scope
            .canonical_path
            .to_string_lossy()
            .into_owned();
        if copies.iter().any(|copy| copy.path == path) {
            continue;
        }
        // Persisted allocation is catalog provenance, not live mount or writer authority.
        let verified = service
            .verify_managed_root(Path::new(&path))
            .ok()
            .and_then(|_| {
                allocation
                    .workspace_scope
                    .verify()
                    .ok()
                    .and_then(|_| engine.open(Path::new(&path)).ok())
            });
        let id = verified
            .as_ref()
            .map(|repo| repo.id().to_owned())
            .unwrap_or_else(|| format!("unavailable-workspace:{id}"));
        copies.push(ScmWorkingCopy {
            id,
            working_copy_id: None,
            name: format!("Agent copy {}", allocation.binding.workspace_id),
            path,
            kind: "agent".into(),
            writable: false,
            blocked_reason: None,
        });
    }
    if copies.len() > 256 {
        return Err(Error::InvalidState(
            "Working-copy catalog exceeds its supported limit.".into(),
        ));
    }
    let selected = if scope.repository_id == "original" {
        original
    } else {
        let selected = copies
            .iter()
            .find(|copy| copy.id == scope.repository_id)
            .ok_or_else(invalid)?;
        if selected.kind == "agent" {
            service.verify_managed_root(Path::new(&selected.path))?;
        }
        engine.open(Path::new(&selected.path)).map_err(git_error)?
    };
    if scope.repository_id != "original" && selected.id() != scope.repository_id {
        return Err(invalid());
    }
    Ok((selected, copies))
}

pub(super) fn scopes(
    engine: &impl Reader,
    repository: &GitRepository,
) -> Result<Vec<PhysicalScope>> {
    let copies = engine.list_working_copies(repository).map_err(git_error)?;
    let mut paths = BTreeSet::new();
    paths.insert(repository.root().to_path_buf());
    paths.insert(repository.common_dir().to_path_buf());
    for copy in copies {
        let other = engine.open(Path::new(&copy.path)).map_err(git_error)?;
        if other.common_dir() != repository.common_dir() {
            return Err(invalid());
        }
        paths.insert(other.root().to_path_buf());
    }
    if paths.len() > 128 {
        return Err(Error::InvalidState(
            "Too many related Git working copies.".into(),
        ));
    }
    paths
        .into_iter()
        .map(|path| PhysicalScope::observe(&path))
        .collect()
}

pub(super) fn blocked(
    store: &Store,
    state: &execution::ExecutionSnapshot,
    scopes: &[PhysicalScope],
) -> Option<String> {
    for scope in scopes {
        if crate::workspace_lifecycle::writer_guard(store, scope).is_err() {
            return Some(
                "Workspace lifecycle recovery currently reserves this working copy.".into(),
            );
        }
        for lease in state.unreleased_writer_leases() {
            if lease.scope.verify().is_err() || overlap(scope, &lease.scope) {
                return Some("An agent, integration, or source-control operation still owns this copy or shared Git metadata. Stop and reconcile its owner before writing.".into());
            }
        }
    }
    None
}
fn overlap(a: &PhysicalScope, b: &PhysicalScope) -> bool {
    a.canonical_path.starts_with(&b.canonical_path)
        || b.canonical_path.starts_with(&a.canonical_path)
        || a.ancestors.contains(&b.identity)
        || b.ancestors.contains(&a.identity)
}
