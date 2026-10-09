//! Human Git mutations share the durable writer namespace, without agent authority.
use super::*;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ScmExecutionRun {
    pub id: Uuid,
    pub project_id: Uuid,
    pub request_digest: String,
    pub leases: Vec<DurableWriterLease>,
    pub started: bool,
    pub finished: bool,
    pub unknown: bool,
}

pub(crate) fn reserve(
    store: &Store,
    session: &CoreSession,
    id: Uuid,
    project_id: Uuid,
    request_digest: String,
    scopes: Vec<PhysicalScope>,
) -> Result<(ScmExecutionRun, ProjectionUpdate, Vec<ProjectionGuard>)> {
    let mut next = ExecutionAuthority::new(store).snapshot()?;
    validate_session(&next, session)?;
    if id.is_nil()
        || next.scm_runs.contains_key(&id)
        || next.direct_chat_runs.contains_key(&id)
        || next.runs.contains_key(&id)
        || next.check_runs.contains_key(&id)
        || next.application_runs.contains_key(&id)
        || next.supervisor_runs.contains_key(&id)
        || next.scm_runs.len() >= 4096
        || scopes.is_empty()
        || scopes.len() > 128
    {
        return Err(invalid());
    }
    let mut lifecycle = None;
    for scope in &scopes {
        scope.verify()?;
        let guard = crate::workspace_lifecycle::writer_guard(store, scope)?;
        if lifecycle
            .as_ref()
            .is_some_and(|old: &ProjectionGuard| old.expected_revision != guard.expected_revision)
        {
            return Err(invalid());
        }
        lifecycle = Some(guard);
        for held in next.unreleased_writer_leases() {
            held.scope.verify()?;
            if scope.overlaps(&held.scope) {
                return Err(Error::Permission("A writer still owns this repository or its shared Git metadata. Stop and reconcile that owner before changing Git state.".into()));
            }
        }
    }
    next.last_writer_generation = next
        .last_writer_generation
        .checked_add(1)
        .ok_or_else(invalid)?;
    let run = ScmExecutionRun {
        id,
        project_id,
        request_digest,
        leases: scopes
            .into_iter()
            .map(|scope| DurableWriterLease {
                generation: next.last_writer_generation,
                admitted_core_generation: session.generation(),
                scope,
                state: LeaseState::Held,
            })
            .collect(),
        started: false,
        finished: false,
        unknown: false,
    };
    next.scm_runs.insert(id, run.clone());
    Ok((
        run,
        companion(next, session)?,
        lifecycle.into_iter().collect(),
    ))
}
pub(crate) fn transition(
    store: &Store,
    session: &CoreSession,
    id: Uuid,
    started: bool,
    terminal: Option<bool>,
) -> Result<ProjectionUpdate> {
    let mut next = ExecutionAuthority::new(store).snapshot()?;
    validate_session(&next, session)?;
    let run = next.scm_runs.get_mut(&id).ok_or_else(invalid)?;
    if run.finished
        || run.unknown
        || run.leases.iter().any(|l| {
            l.admitted_core_generation != session.generation() || l.state != LeaseState::Held
        })
    {
        return Err(invalid());
    }
    if started {
        if run.started {
            return Err(invalid());
        }
        for lease in &run.leases {
            lease.scope.verify()?;
            crate::workspace_lifecycle::writer_guard(store, &lease.scope)?;
        }
        run.started = true;
    }
    if let Some(unknown) = terminal {
        run.finished = !unknown;
        run.unknown = unknown;
        for lease in &mut run.leases {
            lease.state = if unknown {
                LeaseState::ReconciliationRequired
            } else {
                LeaseState::Released
            };
        }
    }
    companion(next, session)
}
fn companion(mut next: ExecutionSnapshot, session: &CoreSession) -> Result<ProjectionUpdate> {
    let revision = next.revision;
    next.revision = revision.checked_add(1).ok_or_else(invalid)?;
    Ok(ProjectionUpdate {
        key: KEY.into(),
        expected_revision: revision,
        value: serde_json::to_value(StoredExecution {
            snapshot: next,
            digest: digest(&(
                "sourceControl",
                session.instance(),
                session.generation(),
                revision,
            ))?,
        })
        .map_err(persistence)?,
    })
}
pub(crate) fn fence_restart(state: &mut ExecutionSnapshot) {
    for run in state.scm_runs.values_mut().filter(|r| !r.finished) {
        run.unknown = true;
        for lease in &mut run.leases {
            lease.state = LeaseState::ReconciliationRequired;
        }
    }
}
pub(crate) fn authenticate_reservations(store: &Store, state: &ExecutionSnapshot) -> Result<()> {
    for (id, run) in &state.scm_runs {
        let original = crate::source_control::authenticated_owner(store, *id)?;
        if run.id != *id
            || run.project_id != original.project_id
            || run.request_digest != original.request_digest
            || run.leases.len() != original.leases.len()
            || run.leases.is_empty()
            || run.leases.iter().zip(&original.leases).any(|(a, b)| {
                a.scope != b.scope
                    || a.generation != b.generation
                    || a.admitted_core_generation != b.admitted_core_generation
            })
            || (run.finished && run.leases.iter().any(|l| l.state != LeaseState::Released))
            || (!run.finished && run.leases.iter().any(|l| l.state == LeaseState::Released))
        {
            return Err(invalid());
        }
        crate::source_control::authenticate_completion(store, run)?;
    }
    Ok(())
}
fn invalid() -> Error {
    Error::Permission(
        "Source-control writer ownership is unavailable or requires reconciliation".into(),
    )
}
/// Fresh-core reconciliation proves only a journaled intent that never reached Started.
pub(crate) fn recover(
    store: &Store,
    session: &CoreSession,
    id: Uuid,
    unstarted: bool,
) -> Result<ProjectionUpdate> {
    let mut next = ExecutionAuthority::new(store).snapshot()?;
    validate_session(&next, session)?;
    let run = next.scm_runs.get_mut(&id).ok_or_else(invalid)?;
    if run.finished || !run.unknown || (unstarted && run.started) {
        return Err(invalid());
    }
    if unstarted {
        run.finished = true;
        run.unknown = false;
        for lease in &mut run.leases {
            lease.state = LeaseState::Released;
        }
    }
    companion(next, session)
}
/// Resolve only Git's local pointer files; never invoke an observer under a DB gate.
/// This also fences linked worktrees created after the SCM catalog was observed.
pub(crate) fn check_git_alias(state: &ExecutionSnapshot, scope: &PhysicalScope) -> Result<()> {
    check_git_alias_inner(state, scope, None)
}
/// A native view of the same authenticated human group may share its own Git
/// metadata. Every other owner and every newly discovered alias still fences.
pub(crate) fn check_git_alias_with_human_group(
    state: &ExecutionSnapshot,
    scope: &PhysicalScope,
    group: &super::direct_chat::HumanWorkspaceGroup<'_>,
) -> Result<()> {
    check_git_alias_inner(state, scope, Some(group))
}
fn check_git_alias_inner(
    state: &ExecutionSnapshot,
    scope: &PhysicalScope,
    human: Option<&super::direct_chat::HumanWorkspaceGroup<'_>>,
) -> Result<()> {
    if let Some(group) = human {
        group.validate_snapshot(state)?;
    }
    if !state.scm_runs.values().any(|r| !r.finished)
        && !state.direct_chat_runs.values().any(|r| !r.finished)
    {
        return Ok(());
    }
    let dot = scope.canonical_path.join(".git");
    let metadata = match std::fs::symlink_metadata(&dot) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(invalid()),
    };
    if metadata.file_type().is_symlink() {
        return Err(invalid());
    }
    let git = if metadata.is_dir() {
        dot
    } else if metadata.is_file() {
        let value = pointer(&dot)?;
        let path = value.strip_prefix("gitdir: ").ok_or_else(invalid)?;
        scope.canonical_path.join(path)
    } else {
        return Err(invalid());
    };
    let common = match std::fs::symlink_metadata(git.join("commondir")) {
        Ok(_) => git.join(pointer(&git.join("commondir"))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => git,
        Err(_) => return Err(invalid()),
    };
    let common = PhysicalScope::observe(&common)?;
    for lease in state
        .scm_runs
        .values()
        .flat_map(|r| &r.leases)
        .chain(state.direct_chat_runs.values().flat_map(|r| &r.leases))
        .filter(|l| l.state != LeaseState::Released)
    {
        if common.overlaps(&lease.scope) && !human.is_some_and(|group| group.allows(lease)) {
            return Err(invalid());
        }
    }
    Ok(())
}
fn pointer(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(persistence)?
        .take(8193)
        .read_to_end(&mut bytes)
        .map_err(persistence)?;
    if bytes.len() > 8192 {
        return Err(invalid());
    }
    let value = std::str::from_utf8(&bytes)
        .map_err(|_| invalid())?
        .trim_end_matches('\n');
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err(invalid());
    }
    Ok(value.to_owned())
}
