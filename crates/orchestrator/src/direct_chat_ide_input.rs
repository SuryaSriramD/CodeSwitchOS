//! Native IDE input is a bounded synchronous effect of an already retained
//! service, not a new launch/admission or a reconstructed writer capability.
use super::*;
use crate::working_copy::WorkingCopyBinding;
use std::{
    fs::OpenOptions,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    sync::Arc,
};

const COPIES: &str = "project.managed-agent-copies.v1";
const MAX_POINTERS: usize = 512;
const POINTER_BYTES: u64 = 4096;
const INPUT_SLICE: usize = 16 * 1024;

/// Opaque process-local binding, retained by the original desktop service.
/// Preparation may inspect Git; the actual input fence never launches it.
pub struct IdeServiceInput {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    binding: WorkingCopyBinding,
    project_root: String,
    original_root: PathBuf,
    root: PathBuf,
    lifecycle: (u64, u64),
    copies_revision: Option<u64>,
    scopes: Vec<PhysicalScope>,
    pointers: Vec<(PathBuf, Pointer)>,
    writer: Option<(Uuid, u64, usize)>,
}
#[derive(PartialEq, Eq)]
enum Pointer {
    Absent,
    Directory(PhysicalScope),
    File { dev: u64, ino: u64, bytes: Vec<u8> },
}
fn pointer(path: &Path) -> Result<Pointer> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Pointer::Absent),
        Err(error) => return Err(persistence(error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(invalid());
    }
    if metadata.is_dir() {
        return Ok(Pointer::Directory(PhysicalScope::observe(path)?));
    }
    if !metadata.is_file() || metadata.len() > POINTER_BYTES {
        return Err(invalid());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(persistence)?;
    let opened = file.metadata().map_err(persistence)?;
    if !opened.is_file()
        || opened.dev() != metadata.dev()
        || opened.ino() != metadata.ino()
        || opened.len() > POINTER_BYTES
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(POINTER_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(persistence)?;
    let after = std::fs::symlink_metadata(path).map_err(persistence)?;
    if bytes.len() as u64 != opened.len()
        || after.dev() != opened.dev()
        || after.ino() != opened.ino()
        || after.len() != opened.len()
        || after.mtime() != opened.mtime()
        || after.mtime_nsec() != opened.mtime_nsec()
        || after.file_type().is_symlink()
    {
        return Err(invalid());
    }
    Ok(Pointer::File {
        dev: opened.dev(),
        ino: opened.ino(),
        bytes,
    })
}
fn project_root(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<String> {
    service
        .project_catalog(session)?
        .projects
        .into_iter()
        .find(|p| p.id == project.to_string())
        .map(|p| p.root_path)
        .ok_or_else(|| Error::Permission("The original IDE project is no longer available.".into()))
}
impl CoordinatorService {
    /// Slow preparation belongs to the original retained startup operation.
    /// The returned binding grants only a same-owner bounded input callback;
    /// it cannot start a process or release the original writer.
    pub fn prepare_ide_service_input(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        binding: &WorkingCopyBinding,
        writer: Option<&DirectChatWriter>,
    ) -> Result<IdeServiceInput> {
        let copies_revision = self
            .store
            .projection_revision(COPIES)
            .map_err(persistence)?;
        let project_root = project_root(self, session, binding.project_id)?;
        let root = self.verify_working_copy(session, binding)?;
        let mut observed = scopes(&root)?;
        let original = PhysicalScope::observe(Path::new(&project_root))?;
        if !observed.contains(&original) {
            observed.push(original.clone());
        }
        // Retain the linked worktree's own git directory as well as its
        // shared common directory: commondir can redirect without changing .git.
        // This discovery is confined to startup, never the input callback.
        for base in [root.as_path(), original.canonical_path.as_path()] {
            for ancestor in base.ancestors() {
                match std::fs::symlink_metadata(ancestor.join(".git")) {
                    Ok(_) => {
                        let repository = GitEngine::discover()
                            .map_err(persistence)?
                            .open(ancestor)
                            .map_err(persistence)?;
                        for path in [repository.git_dir(), repository.common_dir()] {
                            let scope = PhysicalScope::observe(path)?;
                            if !observed.contains(&scope) {
                                observed.push(scope);
                            }
                        }
                        break;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(persistence(error)),
                }
            }
        }
        let mut paths = BTreeSet::new();
        for scope in &observed {
            // Detect added/redirected .git pointers, including a repository
            // above a selected subfolder. No Git command is used at write time.
            for ancestor in scope.canonical_path.ancestors() {
                paths.insert(ancestor.join(".git"));
            }
            paths.insert(scope.canonical_path.join("commondir"));
        }
        if paths.len() > MAX_POINTERS {
            return Err(invalid());
        }
        let pointers = paths
            .into_iter()
            .map(|path| pointer(&path).map(|v| (path, v)))
            .collect::<Result<Vec<_>>>()?;
        // Bind the same verified native copy after the potentially slow discovery.
        if self.verify_working_copy(session, binding)? != root {
            return Err(invalid());
        }
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        let lifecycle =
            crate::project_lifecycle::active_project_fence(&self.store, binding.project_id)?;
        let value = IdeServiceInput {
            service: Arc::clone(self),
            session: Arc::clone(session),
            binding: binding.clone(),
            project_root,
            original_root: original.canonical_path,
            root,
            lifecycle: (
                lifecycle.generation,
                lifecycle.projection_guard.expected_revision,
            ),
            copies_revision,
            scopes: observed,
            pointers,
            writer: writer.map(|w| (w.run_id, w.generation, std::ptr::from_ref(w) as usize)),
        };
        value.validate(writer)?;
        Ok(value)
    }
}
impl IdeServiceInput {
    // Called only while the exact service Store dispatch guard is held.
    fn validate(&self, writer: Option<&DirectChatWriter>) -> Result<()> {
        let state = ExecutionAuthority::new(&self.service.store).snapshot()?;
        validate_session(&state, &self.session)?;
        let lifecycle = crate::project_lifecycle::active_project_fence(
            &self.service.store,
            self.binding.project_id,
        )?;
        if self.lifecycle
            != (
                lifecycle.generation,
                lifecycle.projection_guard.expected_revision,
            )
            || project_root(&self.service, &self.session, self.binding.project_id)?
                != self.project_root
            || Path::new(&self.project_root)
                .canonicalize()
                .map_err(persistence)?
                != self.original_root
            || self
                .service
                .store
                .projection_revision(COPIES)
                .map_err(persistence)?
                != self.copies_revision
        {
            return Err(invalid());
        }
        for scope in &self.scopes {
            scope.verify()?;
            crate::workspace_lifecycle::writer_guard(&self.service.store, scope)?;
        }
        for (path, expected) in &self.pointers {
            if pointer(path)? != *expected {
                return Err(invalid());
            }
        }
        match (self.writer, writer) {
            (None, None) => {}
            (Some((id, generation, address)), Some(writer)) => {
                if id != writer.run_id
                    || generation != writer.generation
                    || address != std::ptr::from_ref(writer) as usize
                    || writer.root_path != self.root
                    || writer.working_copy != self.binding
                    || writer.core_instance != self.session.instance()
                    || writer.core_generation != self.session.generation()
                {
                    return Err(invalid());
                }
                writer.verify()?;
                let run = state.direct_chat_runs.get(&id).ok_or_else(invalid)?;
                if run.project_id != self.binding.project_id
                    || !run.human_workspace
                    || run.native_file_operation
                    || run.finished
                    || run.unknown
                    || run.leases.len() != writer.scopes.len()
                    || run.leases.iter().zip(&writer.scopes).any(|(lease, scope)| {
                        lease.scope != *scope
                            || lease.generation != generation
                            || lease.admitted_core_generation != self.session.generation()
                            || lease.state != LeaseState::Held
                    })
                {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }
    /// The original IDE owner may perform its one attempted process creation
    /// under this same Store fence. It must spend its one-shot state before
    /// spawn and retain the Child immediately, including post-spawn failures.
    /// No Store/service recursion or generic launch capability is returned.
    pub fn with_original_start<T>(
        &self,
        writer: Option<&DirectChatWriter>,
        start: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let _gate = self.service.store.dispatch_guard().map_err(persistence)?;
        self.validate(writer)?;
        start()
    }
    /// Exactly one nonblocking slice. Caller must check its retained Stop and
    /// original unreaped Child inside `write`, after these native checks. Do not
    /// launch a process, wait for input, or reenter any Store/service API here.
    pub fn with_slice<T>(
        &self,
        writer: Option<&DirectChatWriter>,
        bytes: &[u8],
        write: impl FnOnce(&[u8]) -> Result<T>,
    ) -> Result<T> {
        if bytes.is_empty() || bytes.len() > INPUT_SLICE {
            return Err(invalid());
        }
        let _gate = self.service.store.dispatch_guard().map_err(persistence)?;
        self.validate(writer)?;
        write(bytes)
    }
}

#[cfg(test)]
#[path = "direct_chat_ide_input_tests.rs"]
mod tests;
