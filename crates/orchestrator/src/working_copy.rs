//! Stable native working-copy identities, independent of sidebar selection.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    service::CoordinatorService,
    Error, Result,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use codeswitch_storage::{NewEvent, ProjectionGuard};
use codeswitch_workspace::source_control::GitEngine;
use codeswitch_workspace::{
    agent_copy::{capture_baseline, AgentBaseline},
    ManagedRepository, SnapshotLimits,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[path = "working_copy_check_materialization.rs"]
mod check_materialization;
#[path = "working_copy_materialization.rs"]
pub(crate) mod materialization;

const COPIES: &str = "project.managed-agent-copies.v1";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedCopyRecord {
    pub id: String,
    pub project_id: Uuid,
    pub root: PathBuf,
    pub source_root: PathBuf,
    pub baseline_id: String,
    pub binding: Option<WorkingCopyBinding>,
    pub repository: Option<ManagedRepository>,
    pub state: String,
}
#[derive(Default, Serialize, Deserialize)]
struct CopyCatalog {
    revision: u64,
    copies: Vec<ManagedCopyRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkingCopyBinding {
    pub project_id: Uuid,
    pub working_copy_id: String,
    pub root_generation: String,
}

#[derive(Debug)]
pub struct ResolvedWorkingCopy {
    pub binding: WorkingCopyBinding,
    pub root: PathBuf,
}

impl CoordinatorService {
    /// Freeze the original saved files while its native writer already excludes
    /// all other managed mutations. Later peers reuse this baseline, not a live
    /// half-edited tree. Non-Git folders keep ordinary single-agent operation.
    pub(crate) fn capture_run_baseline(
        &self,
        session: &CoreSession,
        writer: &crate::execution::direct_chat::DirectChatWriter,
    ) -> Result<Option<String>> {
        let project_id = self.project_activity_writer(session, writer)?;
        let baseline = if writer.working_copy.working_copy_id.starts_with("agent:") {
            self.agent_copy_baseline(session, &writer.working_copy)?
        } else {
            let engine = GitEngine::discover().map_err(persist)?;
            if engine.open(&writer.root_path).is_err() {
                return Ok(None);
            }
            capture_baseline(&writer.root_path, SnapshotLimits::default()).map_err(persist)?
        };
        let id = baseline.snapshot().id().to_string();
        store_baseline(self, session, project_id, &baseline)?;
        Ok(Some(id))
    }

    pub fn create_peer_working_copy(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        app_parent: &Path,
    ) -> Result<ResolvedWorkingCopy> {
        let view = self.project_activity(session, project_id)?;
        let origin=view.runs.iter().filter(|r|matches!(r.phase,crate::project_activity::RunPhase::Running|crate::project_activity::RunPhase::Queued)).min_by_key(|r|r.created_order)
            .ok_or_else(||Error::InvalidState("There is no active immutable baseline. Start the first conversation before adding a peer.".into()))?;
        let baseline_id = origin.baseline_id.as_ref().ok_or_else(|| {
            Error::InvalidState(
                "Parallel writable agents require a Git repository with a recorded baseline."
                    .into(),
            )
        })?;
        let key = format!("project.agent-baseline.v1.{project_id}.{baseline_id}");
        let value = self
            .store
            .load_projection(&key)
            .map_err(persist)?
            .ok_or_else(|| Error::Persistence("Original run baseline is missing.".into()))?;
        let baseline = read_baseline(self, &key, value.value)?;
        let original = self.resolve_working_copy(session, project_id, "original")?;
        let mut copies = self.materialize_project_agent_copies(
            session,
            &original.binding,
            &baseline,
            app_parent,
            1,
        )?;
        Ok(copies.remove(0))
    }
    pub fn resolve_working_copy(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        working_copy_id: &str,
    ) -> Result<ResolvedWorkingCopy> {
        self.resolve_working_copy_reader(session, project_id, working_copy_id, false)
    }
    pub(crate) fn resolve_working_copy_process_free(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        working_copy_id: &str,
    ) -> Result<ResolvedWorkingCopy> {
        self.resolve_working_copy_reader(session, project_id, working_copy_id, true)
    }
    fn resolve_working_copy_reader(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        working_copy_id: &str,
        process_free: bool,
    ) -> Result<ResolvedWorkingCopy> {
        check_session(self, session)?;
        let catalog = self.project_catalog(session)?;
        let project = catalog
            .projects
            .iter()
            .find(|p| p.id == project_id.to_string())
            .ok_or_else(|| Error::Permission("This project is no longer available.".into()))?;
        let original = Path::new(&project.root_path)
            .canonicalize()
            .map_err(persist)?;
        let root = if working_copy_id == "original" {
            original.clone()
        } else if working_copy_id.starts_with("agent:") {
            let catalog = load_copies(self)?;
            let copy = catalog
                .copies
                .iter()
                .find(|c| {
                    c.project_id == project_id && c.id == working_copy_id && c.state == "ready"
                })
                .ok_or_else(|| {
                    Error::Permission(
                        "The managed repository is unavailable or needs reconciliation.".into(),
                    )
                })?;
            self.verify_managed_root(&copy.root)?;
            if copy.source_root != original {
                return Err(Error::Permission(
                    "The managed copy's source project changed.".into(),
                ));
            }
            let saved = copy
                .binding
                .as_ref()
                .ok_or_else(|| Error::Permission("Managed copy identity is missing.".into()))?;
            if generation_with_reader(
                project_id,
                working_copy_id,
                &original,
                &copy.root,
                process_free,
            )? != saved.root_generation
            {
                return Err(Error::Permission(
                    "The managed repository was replaced.".into(),
                ));
            }
            let repo = if process_free {
                codeswitch_workspace::source_control::NativeGitRead
                    .open(&copy.root)
                    .map_err(persist)?
            } else {
                GitEngine::discover()
                    .map_err(persist)?
                    .open(&copy.root)
                    .map_err(persist)?
            };
            if repo.common_dir().starts_with(&original)
                || !repo.common_dir().starts_with(&copy.root)
            {
                return Err(Error::Permission(
                    "Agent repositories must have independent Git metadata.".into(),
                ));
            }
            repo.verify().map_err(persist)?;
            copy.root.clone()
        } else {
            let repository = if process_free {
                codeswitch_workspace::source_control::NativeGitRead
                    .open(&original)
                    .map_err(persist)?
            } else {
                GitEngine::discover()
                    .map_err(persist)?
                    .open(&original)
                    .map_err(persist)?
            };
            let copies = if process_free {
                codeswitch_workspace::source_control::NativeGitRead
                    .list_working_copies(&repository)
                    .map_err(persist)?
            } else {
                GitEngine::discover()
                    .map_err(persist)?
                    .list_working_copies(&repository)
                    .map_err(persist)?
            };
            let copy = copies
                .into_iter()
                .find(|c| c.id == working_copy_id)
                .ok_or_else(|| {
                    Error::Permission("This working copy does not belong to the project.".into())
                })?;
            let opened = if process_free {
                codeswitch_workspace::source_control::NativeGitRead
                    .open(Path::new(&copy.path))
                    .map_err(persist)?
            } else {
                GitEngine::discover()
                    .map_err(persist)?
                    .open(Path::new(&copy.path))
                    .map_err(persist)?
            };
            if opened.id() != working_copy_id || opened.common_dir() != repository.common_dir() {
                return Err(Error::Permission(
                    "The working-copy identity changed.".into(),
                ));
            }
            opened.verify().map_err(persist)?;
            opened.root().to_path_buf()
        };
        let root_generation =
            generation_with_reader(project_id, working_copy_id, &original, &root, process_free)?;
        check_session(self, session)?;
        Ok(ResolvedWorkingCopy {
            binding: WorkingCopyBinding {
                project_id,
                working_copy_id: working_copy_id.into(),
                root_generation,
            },
            root,
        })
    }

    pub fn verify_working_copy(
        &self,
        session: &CoreSession,
        binding: &WorkingCopyBinding,
    ) -> Result<PathBuf> {
        let resolved =
            self.resolve_working_copy(session, binding.project_id, &binding.working_copy_id)?;
        if resolved.binding != *binding {
            return Err(Error::Permission(
                "The project folder or working copy was replaced. Reopen it before making changes."
                    .into(),
            ));
        }
        Ok(resolved.root)
    }

    pub(crate) fn verify_working_copy_process_free(
        &self,
        session: &CoreSession,
        binding: &WorkingCopyBinding,
    ) -> Result<PathBuf> {
        let resolved = self.resolve_working_copy_reader(
            session,
            binding.project_id,
            &binding.working_copy_id,
            true,
        )?;
        if resolved.binding != *binding {
            return Err(Error::Permission(
                "The working-copy identity changed.".into(),
            ));
        }
        Ok(resolved.root)
    }

    /// Native callers supply the private app workspace parent, never an IPC path.
    /// All siblings are made from one immutable captured saved-files baseline.
    /// A durable intent precedes copy-content effects; native parent setup is
    /// separately lifecycle-guarded. Incomplete copies are
    /// retained for inspection and never replayed on app startup.
    pub fn create_agent_working_copies(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        app_parent: &Path,
        count: usize,
    ) -> Result<Vec<ResolvedWorkingCopy>> {
        if !(1..=4).contains(&count) {
            return Err(Error::InvalidInput(
                "Create between one and four agent copies.".into(),
            ));
        }
        let original = self.resolve_working_copy(session, project_id, "original")?;
        let baseline =
            capture_baseline(&original.root, SnapshotLimits::default()).map_err(persist)?;
        self.materialize_project_agent_copies(
            session,
            &original.binding,
            &baseline,
            app_parent,
            count,
        )
    }

    pub fn materialize_project_agent_copies(
        &self,
        session: &CoreSession,
        original: &WorkingCopyBinding,
        baseline: &AgentBaseline,
        app_parent: &Path,
        count: usize,
    ) -> Result<Vec<ResolvedWorkingCopy>> {
        if original.working_copy_id != "original" || !(1..=4).contains(&count) {
            return Err(Error::InvalidInput("Invalid agent copy request.".into()));
        }
        let source = self.verify_working_copy(session, original)?;
        if baseline.snapshot().source_root() != source {
            return Err(Error::Permission(
                "Snapshot belongs to a different project.".into(),
            ));
        }
        baseline.snapshot().verify_integrity().map_err(persist)?;
        use std::{
            os::unix::fs::{OpenOptionsExt, PermissionsExt},
            sync::Arc,
        };
        let initial = self.store.dispatch_guard().map_err(persist)?;
        check_session(self, session)?;
        let lifecycle =
            crate::project_lifecycle::active_project_fence(&self.store, original.project_id)?;
        // The native parent setup shares exclusion with deletion. Copy
        // contents are independently gated at every mutation below.
        std::fs::create_dir_all(app_parent).map_err(persist)?;
        let meta = std::fs::symlink_metadata(app_parent).map_err(persist)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(Error::Permission(
                "Private workspace parent changed.".into(),
            ));
        }
        let parent = app_parent.canonicalize().map_err(persist)?;
        if parent.starts_with(&source) || source.starts_with(&parent) {
            return Err(Error::Permission(
                "Agent repositories must be outside the original project.".into(),
            ));
        }
        let parent_file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&parent)
            .map_err(persist)?;
        let opened = parent_file.metadata().map_err(persist)?;
        if meta.dev() != opened.dev() || meta.ino() != opened.ino() {
            return Err(Error::Permission(
                "Private workspace parent changed.".into(),
            ));
        }
        parent_file
            .set_permissions(std::fs::Permissions::from_mode(0o700))
            .map_err(persist)?;
        drop(initial);
        store_baseline(self, session, original.project_id, baseline)?;
        let immutable = Arc::new(baseline.clone());
        let mut result = Vec::new();
        for _ in 0..count {
            result.push(
                self.materialize_original_agent_copy(
                    session,
                    original,
                    Arc::clone(&immutable),
                    &parent,
                    &parent_file,
                    &lifecycle,
                )?
                .0,
            );
        }
        Ok(result)
    }

    pub fn managed_agent_copies(
        &self,
        session: &CoreSession,
        project_id: Uuid,
    ) -> Result<Vec<ManagedCopyRecord>> {
        self.resolve_working_copy(session, project_id, "original")?;
        Ok(load_copies(self)?
            .copies
            .into_iter()
            .filter(|c| c.project_id == project_id)
            .collect())
    }

    pub(crate) fn managed_agent_copies_process_free(
        &self,
        session: &CoreSession,
        project_id: Uuid,
    ) -> Result<Vec<ManagedCopyRecord>> {
        self.resolve_working_copy_reader(session, project_id, "original", true)?;
        Ok(load_copies(self)?
            .copies
            .into_iter()
            .filter(|c| c.project_id == project_id)
            .collect())
    }

    /// A reviewed integration may need a disposable check copy. Only the
    /// native integration service can register fresh materializer provenance;
    /// JSON paths or an old catalogue record cannot recreate this capability.
    pub(crate) fn register_integration_working_copy(
        &self,
        session: &CoreSession,
        original: &WorkingCopyBinding,
        baseline: &AgentBaseline,
        fresh: codeswitch_workspace::agent_copy::NewAgentCopy,
    ) -> Result<ResolvedWorkingCopy> {
        if original.working_copy_id != "original" {
            return Err(Error::Permission(
                "Integration checks must retain their original project binding.".into(),
            ));
        }
        let source = self.verify_working_copy(session, original)?;
        baseline.snapshot().verify_integrity().map_err(persist)?;
        let destination = fresh.repository().root.clone();
        if destination.starts_with(&source)
            || source.starts_with(&destination)
            || fresh.repository().snapshot_id != baseline.snapshot().id()
        {
            return Err(Error::Permission(
                "Invalid integration check copy provenance.".into(),
            ));
        }
        let descriptor =
            std::fs::File::from(fresh.directory().try_clone_to_owned().map_err(persist)?);
        let held = descriptor.metadata().map_err(persist)?;
        let published = std::fs::symlink_metadata(&destination).map_err(persist)?;
        if !published.is_dir()
            || published.file_type().is_symlink()
            || held.dev() != published.dev()
            || held.ino() != published.ino()
        {
            return Err(Error::Permission(
                "Integration check copy changed during registration.".into(),
            ));
        }
        let engine = GitEngine::discover().map_err(persist)?;
        let repo = engine.open(&destination).map_err(persist)?;
        repo.verify().map_err(persist)?;
        if !repo.common_dir().starts_with(&destination) {
            return Err(Error::Permission(
                "Integration checks need independent Git metadata.".into(),
            ));
        }
        store_baseline(self, session, original.project_id, baseline)?;
        let id = format!("agent:{}", Uuid::new_v4());
        let binding = WorkingCopyBinding {
            project_id: original.project_id,
            working_copy_id: id.clone(),
            root_generation: generation(original.project_id, &id, &source, &destination)?,
        };
        let record = ManagedCopyRecord {
            id,
            project_id: original.project_id,
            root: destination.clone(),
            source_root: source,
            baseline_id: baseline.snapshot().id().into(),
            binding: Some(binding.clone()),
            repository: Some(fresh.repository().clone()),
            state: "ready".into(),
        };
        update_copies(self, session, |catalog| {
            if catalog.copies.len() >= 256 {
                return Err(Error::InvalidState(
                    "Managed copy catalogue is full.".into(),
                ));
            }
            catalog.copies.push(record.clone());
            Ok(())
        })?;
        Ok(ResolvedWorkingCopy {
            binding,
            root: destination,
        })
    }

    pub fn agent_copy_baseline(
        &self,
        session: &CoreSession,
        binding: &WorkingCopyBinding,
    ) -> Result<AgentBaseline> {
        self.verify_working_copy(session, binding)?;
        let copies = load_copies(self)?;
        let copy = copies
            .copies
            .iter()
            .find(|c| c.id == binding.working_copy_id && c.project_id == binding.project_id)
            .ok_or_else(|| Error::Permission("Managed copy is missing.".into()))?;
        let key = format!(
            "project.agent-baseline.v1.{}.{}",
            binding.project_id, copy.baseline_id
        );
        let value = self
            .store
            .load_projection(&key)
            .map_err(persist)?
            .ok_or_else(|| Error::Persistence("Immutable baseline is missing.".into()))?;
        let baseline = read_baseline(self, &key, value.value)?;
        baseline.snapshot().verify_integrity().map_err(persist)?;
        Ok(baseline)
    }
}

fn load_copies(service: &CoordinatorService) -> Result<CopyCatalog> {
    let Some(p) = service.store.load_projection(COPIES).map_err(persist)? else {
        return Ok(CopyCatalog::default());
    };
    let catalog: CopyCatalog = serde_json::from_value(p.value).map_err(persist)?;
    if catalog.revision != p.revision {
        return Err(Error::Persistence(
            "Managed copy catalogue revision changed.".into(),
        ));
    }
    Ok(catalog)
}
fn store_baseline(
    service: &CoordinatorService,
    session: &CoreSession,
    project_id: Uuid,
    baseline: &AgentBaseline,
) -> Result<()> {
    store_baseline_with_original_lifecycle(service, session, project_id, baseline, None, None)
}
fn store_baseline_with_original_lifecycle(
    service: &CoordinatorService,
    session: &CoreSession,
    project_id: Uuid,
    baseline: &AgentBaseline,
    original: Option<&crate::project_lifecycle::ActiveProjectFence>,
    issue: Option<&crate::external_connections::issue_task::IssueCopyFence>,
) -> Result<()> {
    let key = format!(
        "project.agent-baseline.v1.{project_id}.{}",
        baseline.snapshot().id()
    );
    let initial_gate = service.store.dispatch_guard().map_err(persist)?;
    if let Some(issue) = issue {
        issue.require(&initial_gate)?;
    }
    check_session(service, session)?;
    let lifecycle = match original {
        Some(original) => {
            require_baseline_lifecycle(service, project_id, original)?;
            original.clone()
        }
        None => crate::project_lifecycle::active_project_fence(&service.store, project_id)?,
    };
    if service
        .store
        .load_projection(&key)
        .map_err(persist)?
        .is_some()
    {
        return Ok(());
    }
    drop(initial_gate);
    let bytes = serde_json::to_vec(baseline).map_err(persist)?;
    let mut chunks = Vec::new();
    for (index, chunk) in bytes.chunks(2 * 1024 * 1024).enumerate() {
        let digest = format!("{:x}", Sha256::digest(chunk));
        let chunk_key = format!("{key}.chunk.{index}.{digest}");
        let gate = service.store.dispatch_guard().map_err(persist)?;
        if let Some(issue) = issue {
            issue.require(&gate)?;
        }
        let revision = check_session(service, session)?;
        require_baseline_lifecycle(service, project_id, &lifecycle)?;
        if service
            .store
            .load_projection(&chunk_key)
            .map_err(persist)?
            .is_none()
        {
            service
                .store
                .commit_with_inventory_with_dispatch(
                    &gate,
                    &chunk_key,
                    0,
                    &Uuid::new_v4().to_string(),
                    &serde_json::json!({"data":STANDARD.encode(chunk)}),
                    &[],
                    &[],
                    &[
                        ProjectionGuard {
                            key: crate::execution::KEY.into(),
                            expected_revision: revision,
                        },
                        lifecycle.projection_guard.clone(),
                    ],
                    &codeswitch_storage::CommitInventory::project(&project_id.to_string(), 0),
                )
                .map_err(persist)?;
        }
        chunks.push(digest);
    }
    // Publication is the final small atomic commit. A partial write has no
    // manifest and cannot be mistaken for a complete runnable baseline.
    let gate = service.store.dispatch_guard().map_err(persist)?;
    if let Some(issue) = issue {
        issue.require(&gate)?;
    }
    let revision = check_session(service, session)?;
    require_baseline_lifecycle(service, project_id, &lifecycle)?;
    if service
        .store
        .load_projection(&key)
        .map_err(persist)?
        .is_none()
    {
        service.store.commit_with_inventory_with_dispatch(&gate,&key,0,&Uuid::new_v4().to_string(),&serde_json::json!({"schema":1,"byteLength":bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes)),"chunks":chunks}),&[],&[],&[ProjectionGuard{key:crate::execution::KEY.into(),expected_revision:revision}, lifecycle.projection_guard.clone()],&codeswitch_storage::CommitInventory::project(&project_id.to_string(), 0)).map_err(persist)?;
    }
    Ok(())
}
fn require_baseline_lifecycle(
    service: &CoordinatorService,
    project_id: Uuid,
    original: &crate::project_lifecycle::ActiveProjectFence,
) -> Result<()> {
    let current = crate::project_lifecycle::active_project_fence(&service.store, project_id)?;
    if current.generation != original.generation
        || current.projection_guard.expected_revision != original.projection_guard.expected_revision
    {
        return Err(Error::Permission(
            "Project lifecycle changed during baseline retention.".into(),
        ));
    }
    Ok(())
}

fn read_baseline(
    service: &CoordinatorService,
    key: &str,
    value: serde_json::Value,
) -> Result<AgentBaseline> {
    if value.get("schema").and_then(|v| v.as_u64()) != Some(1) {
        return serde_json::from_value(value).map_err(persist);
    }
    let size = value
        .get("byteLength")
        .and_then(|v| v.as_u64())
        .filter(|n| *n <= 1536 * 1024 * 1024)
        .ok_or_else(|| Error::Persistence("Baseline size is invalid.".into()))?;
    let chunks = value
        .get("chunks")
        .and_then(|v| v.as_array())
        .filter(|c| c.len() <= 768)
        .ok_or_else(|| Error::Persistence("Baseline chunk inventory is invalid.".into()))?;
    let mut bytes = Vec::new();
    for (index, digest) in chunks.iter().enumerate() {
        let digest = digest
            .as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| Error::Persistence("Baseline chunk identity is invalid.".into()))?;
        let chunk = service
            .store
            .load_projection(&format!("{key}.chunk.{index}.{digest}"))
            .map_err(persist)?
            .ok_or_else(|| {
                Error::Persistence("Baseline history is incomplete; no run may use it.".into())
            })?;
        let data = STANDARD
            .decode(
                chunk
                    .value
                    .get("data")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| Error::Persistence("Baseline chunk is invalid.".into()))?,
            )
            .map_err(persist)?;
        if format!("{:x}", Sha256::digest(&data)) != digest || data.len() > 2 * 1024 * 1024 {
            return Err(Error::Persistence(
                "Baseline chunk verification failed.".into(),
            ));
        }
        bytes.extend(data);
    }
    if bytes.len() as u64 != size
        || value.get("sha256").and_then(|v| v.as_str())
            != Some(format!("{:x}", Sha256::digest(&bytes)).as_str())
    {
        return Err(Error::Persistence(
            "Baseline manifest verification failed.".into(),
        ));
    }
    serde_json::from_slice(&bytes).map_err(persist)
}
fn update_copies(
    service: &CoordinatorService,
    session: &CoreSession,
    change: impl FnOnce(&mut CopyCatalog) -> Result<()>,
) -> Result<()> {
    let gate = service.store.dispatch_guard().map_err(persist)?;
    update_copies_with_dispatch(service, session, &gate, Uuid::new_v4(), change).map(|_| ())
}
fn update_copies_with_dispatch(
    service: &CoordinatorService,
    session: &CoreSession,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    command: Uuid,
    change: impl FnOnce(&mut CopyCatalog) -> Result<()>,
) -> Result<codeswitch_storage::GuardedCommitWitness> {
    let core = check_session(service, session)?;
    let mut catalog = load_copies(service)?;
    let expected = catalog.revision;
    let before = copy_projects(&catalog)?;
    change(&mut catalog)?;
    let after = copy_projects(&catalog)?;
    let mut guards = vec![ProjectionGuard {
        key: crate::execution::KEY.into(),
        expected_revision: core,
    }];
    for project in before
        .keys()
        .chain(after.keys())
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
    {
        if before.get(&project) != after.get(&project) {
            guards.push(
                crate::project_lifecycle::active_project_fence(&service.store, project)?
                    .projection_guard,
            );
        }
    }
    catalog.revision += 1;
    let projection = serde_json::to_value(&catalog).map_err(persist)?;
    let events = [NewEvent::new(
        "managed-agent-copies",
        "copyLifecycle",
        serde_json::json!({"revision":catalog.revision}),
    )];
    let command = command.to_string();
    let inventory = copy_catalogue_inventory();
    let result = service
        .store
        .commit_with_inventory_with_dispatch(
            gate,
            COPIES,
            expected,
            &command,
            &projection,
            &events,
            &[],
            &guards,
            &inventory,
        )
        .map_err(persist)?;
    if result.duplicate {
        return Err(Error::Permission(
            "The copy catalogue write was already used.".into(),
        ));
    }
    service
        .store
        .observe_inventoried_commit_with_dispatch(
            gate,
            COPIES,
            expected,
            &command,
            &projection,
            &events,
            &guards,
            &inventory,
        )
        .map_err(persist)
}

// The shared catalogue and its revision-only event use application ownership.
// This protects retained records for every project without truncating the
// owner list to the inventory project limit. Baseline bodies remain separately
// project-owned; this aggregate does not certify physical copy cleanup.
fn copy_catalogue_inventory() -> codeswitch_storage::CommitInventory {
    let shared = codeswitch_storage::InventoryAttribution {
        ownership: codeswitch_storage::InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    codeswitch_storage::CommitInventory {
        primary: shared.clone(),
        command: shared.clone(),
        companions: Default::default(),
        events: vec![shared],
    }
}

// Compare every affected project, including removals or ownership changes.
// Unmodified records of another fenced project remain historical protection.
fn copy_projects(
    catalog: &CopyCatalog,
) -> Result<std::collections::BTreeMap<Uuid, Vec<serde_json::Value>>> {
    let mut result: std::collections::BTreeMap<Uuid, Vec<serde_json::Value>> =
        std::collections::BTreeMap::new();
    for record in &catalog.copies {
        result
            .entry(record.project_id)
            .or_default()
            .push(serde_json::to_value(record).map_err(persist)?);
    }
    Ok(result)
}

pub(crate) fn check_session(service: &CoordinatorService, session: &CoreSession) -> Result<u64> {
    let state = ExecutionAuthority::new(&service.store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
    {
        return Err(Error::Permission(
            "The original application session is no longer active.".into(),
        ));
    }
    Ok(state.revision)
}

pub(crate) fn generation(project: Uuid, id: &str, original: &Path, root: &Path) -> Result<String> {
    generation_with_reader(project, id, original, root, false)
}
fn generation_with_reader(
    project: Uuid,
    id: &str,
    original: &Path,
    root: &Path,
    process_free: bool,
) -> Result<String> {
    let mut digest = Sha256::new();
    digest.update(project.as_bytes());
    digest.update(id.as_bytes());
    for path in [original, root] {
        let metadata = std::fs::symlink_metadata(path).map_err(persist)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(Error::Permission(
                "Working-copy folder is unavailable.".into(),
            ));
        }
        digest.update(path.as_os_str().as_encoded_bytes());
        digest.update(metadata.dev().to_le_bytes());
        digest.update(metadata.ino().to_le_bytes());
        // Replacing .git or redirecting a linked working copy invalidates the
        // saved binding even when the enclosing folder itself was not replaced.
        if path.join(".git").symlink_metadata().is_ok() {
            let repository = if process_free {
                codeswitch_workspace::source_control::NativeGitRead
                    .open(path)
                    .map_err(persist)?
            } else {
                GitEngine::discover()
                    .map_err(persist)?
                    .open(path)
                    .map_err(persist)?
            };
            repository.verify().map_err(persist)?;
            let git = std::fs::symlink_metadata(repository.common_dir()).map_err(persist)?;
            digest.update(repository.common_dir().as_os_str().as_encoded_bytes());
            digest.update(git.dev().to_le_bytes());
            digest.update(git.ino().to_le_bytes());
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
#[path = "working_copy_lifecycle_tests.rs"]
mod lifecycle_tests;
