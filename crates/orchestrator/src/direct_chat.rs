//! Direct Codex conversations share ordinary project writer exclusion. These
//! Rust-only tokens do not register a production team or change provider gates.
use super::*;
use crate::service::CoordinatorService;
use codeswitch_workspace::source_control::GitEngine;
use serde_json::Value;
use std::collections::BTreeSet;
const RESERVATIONS: &str = "application:direct-chat-reservations";
const JOURNAL: &str = "desktop.direct-chat-journal.v1";
const MAX_RUNS: usize = 4096;
const MAX_JOURNAL: usize = 16 * 1024 * 1024;

#[path = "direct_chat_history_ownership.rs"]
pub mod history_ownership;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DirectChatExecutionRun {
    id: Uuid,
    project_id: Uuid,
    pub(crate) leases: Vec<DurableWriterLease>,
    pub(crate) finished: bool,
    unknown: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    human_workspace: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    native_file_operation: bool,
}
#[derive(Clone, Copy)]
enum WriterKind {
    Agent,
    Human,
    NativeFile,
}

/// Retained by the original native runner, never reconstructed from IPC or a
/// saved journal. A dropped token does not release the durable reservation.
#[derive(Debug)]
pub struct DirectChatWriter {
    pub run_id: Uuid,
    pub root_path: PathBuf,
    pub generation: u64,
    pub working_copy: crate::working_copy::WorkingCopyBinding,
    core_instance: Uuid,
    core_generation: u64,
    scopes: Vec<PhysicalScope>,
}
impl DirectChatWriter {
    pub fn verify(&self) -> Result<()> {
        if !self
            .scopes
            .iter()
            .any(|s| s.canonical_path == self.root_path)
        {
            return Err(invalid());
        }
        for scope in &self.scopes {
            scope.verify()?;
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    revision: u64,
    run: DirectChatExecutionRun,
}

impl CoordinatorService {
    /// A retained typed owner means the original UUID was already consumed,
    /// even if its file-operation receipt bodies are unavailable.
    pub(crate) fn native_file_original_retained(&self, run_id: Uuid) -> Result<bool> {
        let state = ExecutionAuthority::new(&self.store).snapshot()?;
        Ok(state
            .direct_chat_runs
            .get(&run_id)
            .is_some_and(|run| run.native_file_operation))
    }
    /// Read-only proof for a terminal, authenticated native-file observation.
    /// This neither reconstructs a writer token nor changes any lease state.
    pub(crate) fn native_file_writer_release_observed(
        &self,
        run_id: Uuid,
        project_id: Uuid,
        generation: u64,
        core_generation: u64,
    ) -> Result<bool> {
        let state = ExecutionAuthority::new(&self.store).snapshot()?;
        let run = state.direct_chat_runs.get(&run_id).ok_or_else(invalid)?;
        if run.project_id != project_id
            || !run.native_file_operation
            || !run.human_workspace
            || run.leases.is_empty()
            || run.leases.iter().any(|lease| {
                lease.generation != generation || lease.admitted_core_generation != core_generation
            })
        {
            return Err(invalid());
        }
        Ok(run.finished
            && !run.unknown
            && run
                .leases
                .iter()
                .all(|lease| lease.state == LeaseState::Released))
    }
    /// A bounded synchronous editor write shares the atomic admission gate with
    /// Git and agents. Unlike a process owner, this closure cannot outlive its
    /// caller; atomic file replacement needs no persistent run per keystroke/save.
    /// Native callers must not launch processes or call back into this service.
    pub fn with_project_file_write<T>(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        expected_project_revision: u64,
        write: impl FnOnce(&Path) -> Result<T>,
    ) -> Result<T> {
        self.direct_chat_project(project_id, expected_project_revision)?;
        let resolved = self.resolve_working_copy(session, project_id, "original")?;
        self.with_bound_file_write(
            session,
            &resolved.binding,
            Some(expected_project_revision),
            write,
        )
    }

    /// Version-checked writes are bound to the native-selected copy, independently
    /// of later navigation. They can share a settled human workspace owner only.
    pub fn with_working_copy_file_write<T>(
        &self,
        session: &CoreSession,
        binding: &crate::working_copy::WorkingCopyBinding,
        write: impl FnOnce(&Path) -> Result<T>,
    ) -> Result<T> {
        self.with_bound_file_write(session, binding, None, write)
    }
    fn with_bound_file_write<T>(
        &self,
        session: &CoreSession,
        binding: &crate::working_copy::WorkingCopyBinding,
        selected_revision: Option<u64>,
        write: impl FnOnce(&Path) -> Result<T>,
    ) -> Result<T> {
        let root = self.verify_working_copy(session, binding)?;
        let scopes = scopes(&root)?;
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        crate::project_lifecycle::active_project_fence(&self.store, binding.project_id)?;
        if let Some(revision) = selected_revision {
            self.direct_chat_project(binding.project_id, revision)?;
        }
        self.verify_working_copy(session, binding)?;
        let state = ExecutionAuthority::new(&self.store).snapshot()?;
        validate_session(&state, session)?;
        for scope in &scopes {
            scope.verify()?;
            scm::check_git_alias(&state, scope)?;
            crate::workspace_lifecycle::writer_guard(&self.store, scope)?;
            for held in state.unreleased_writer_leases() {
                held.scope.verify()?;
                if scope.overlaps(&held.scope) {
                    if state.direct_chat_runs.values().any(|run| {
                        run.human_workspace
                            && !run.native_file_operation
                            && run.project_id == binding.project_id
                            && !run.finished
                            && !run.unknown
                            && run.leases.iter().any(|lease| {
                                lease.generation == held.generation
                                    && lease.admitted_core_generation == session.generation()
                            })
                    }) {
                        continue;
                    }
                    return Err(Error::Permission(
                        "Wait for this working copy's agent or Git operation before saving.".into(),
                    ));
                }
            }
        }
        write(&root)
    }

    /// Hold native mutation exclusion while capturing or checking a handoff.
    /// This is not evidence that an escaped provider descendant has terminated.
    pub fn with_settled_working_copy<T>(
        &self,
        session: &CoreSession,
        binding: &crate::working_copy::WorkingCopyBinding,
        inspect: impl FnOnce(&Path) -> Result<T>,
    ) -> Result<T> {
        let root = self.verify_working_copy(session, binding)?;
        let scopes = scopes(&root)?;
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        self.verify_working_copy(session, binding)?;
        let state = ExecutionAuthority::new(&self.store).snapshot()?;
        validate_session(&state, session)?;
        for scope in &scopes {
            scope.verify()?;
            scm::check_git_alias(&state, scope)?;
            crate::workspace_lifecycle::writer_guard(&self.store, scope)?;
            for held in state.unreleased_writer_leases() {
                held.scope.verify()?;
                if scope.overlaps(&held.scope) {
                    return Err(Error::Permission("This copy has an active or uncertain editor, terminal, Git or agent owner. Settle it before handoff.".into()));
                }
            }
        }
        inspect(&root)
    }

    pub fn reserve_direct_chat_writer(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        expected_project_revision: u64,
        run_id: Uuid,
    ) -> Result<DirectChatWriter> {
        self.reserve_workspace_writer(
            session,
            project_id,
            expected_project_revision,
            run_id,
            WriterKind::Agent,
            None,
        )
    }

    /// Manual terminals and native version-checked editor writes share one human
    /// workspace group. Other writers remain exclusive, including uncertain runs.
    pub fn reserve_human_workspace_writer(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        expected_project_revision: u64,
        run_id: Uuid,
    ) -> Result<DirectChatWriter> {
        self.reserve_workspace_writer(
            session,
            project_id,
            expected_project_revision,
            run_id,
            WriterKind::Human,
            None,
        )
    }

    pub fn reserve_human_working_copy_writer(
        &self,
        session: &CoreSession,
        binding: &crate::working_copy::WorkingCopyBinding,
        run_id: Uuid,
    ) -> Result<DirectChatWriter> {
        self.reserve_workspace_writer(
            session,
            binding.project_id,
            0,
            run_id,
            WriterKind::Human,
            Some(binding),
        )
    }

    pub(crate) fn reserve_native_file_writer(
        &self,
        session: &CoreSession,
        binding: &crate::working_copy::WorkingCopyBinding,
        run_id: Uuid,
    ) -> Result<DirectChatWriter> {
        self.reserve_workspace_writer(
            session,
            binding.project_id,
            0,
            run_id,
            WriterKind::NativeFile,
            Some(binding),
        )
    }

    pub fn reserve_working_copy_writer(
        &self,
        session: &CoreSession,
        binding: &crate::working_copy::WorkingCopyBinding,
        run_id: Uuid,
    ) -> Result<DirectChatWriter> {
        self.reserve_workspace_writer(
            session,
            binding.project_id,
            0,
            run_id,
            WriterKind::Agent,
            Some(binding),
        )
    }

    fn reserve_workspace_writer(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        expected_project_revision: u64,
        run_id: Uuid,
        kind: WriterKind,
        binding: Option<&crate::working_copy::WorkingCopyBinding>,
    ) -> Result<DirectChatWriter> {
        let human_workspace = matches!(kind, WriterKind::Human | WriterKind::NativeFile);
        if project_id.is_nil() || run_id.is_nil() {
            return Err(invalid());
        }
        if binding.is_none() {
            self.direct_chat_project(project_id, expected_project_revision)?;
        }
        let resolved = self.resolve_working_copy(
            session,
            project_id,
            binding.map_or("original", |b| b.working_copy_id.as_str()),
        )?;
        if binding.is_some_and(|b| *b != resolved.binding) {
            return Err(invalid());
        }
        let working_copy = resolved.binding;
        let root = resolved.root;
        // Git observers run before taking the database gate. Their physical
        // scope identities are rechecked immediately before the atomic grant.
        let scopes = scopes(&root)?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        if binding.is_none() {
            self.direct_chat_project(project_id, expected_project_revision)?;
        }
        self.verify_working_copy(session, &working_copy)?;
        let mut next = ExecutionAuthority::new(&self.store).snapshot()?;
        validate_session(&next, session)?;
        if next.direct_chat_runs.len() >= MAX_RUNS
            || next.direct_chat_runs.contains_key(&run_id)
            || next.scm_runs.contains_key(&run_id)
            || next.runs.contains_key(&run_id)
            || next.supervisor_runs.contains_key(&run_id)
            || next.check_runs.contains_key(&run_id)
            || next.application_runs.contains_key(&run_id)
        {
            return Err(invalid());
        }
        let catalog = self.project_catalog(session)?;
        let mut guards = vec![
            ProjectionGuard {
                key: crate::service::PROJECTION_KEY.into(),
                expected_revision: if binding.is_some() {
                    catalog.project_revision
                } else {
                    expected_project_revision
                },
            },
            ProjectionGuard {
                key: crate::service::projects::KEY.into(),
                expected_revision: catalog.revision,
            },
        ];
        for scope in &scopes {
            scope.verify()?;
            scm::check_git_alias(&next, scope)?;
            let lifecycle = crate::workspace_lifecycle::writer_guard(&self.store, scope)?;
            if let Some(old) = guards.iter().find(|g| g.key == lifecycle.key) {
                if old.expected_revision != lifecycle.expected_revision {
                    return Err(invalid());
                }
            } else {
                guards.push(lifecycle);
            }
            for held in next.unreleased_writer_leases() {
                held.scope.verify()?;
                if scope.overlaps(&held.scope) {
                    if human_workspace
                        && next.direct_chat_runs.values().any(|run| {
                            run.human_workspace
                                && !run.native_file_operation
                                && run.project_id == project_id
                                && !run.finished
                                && !run.unknown
                                && run.leases.iter().any(|lease| {
                                    lease.generation == held.generation
                                        && lease.admitted_core_generation == session.generation()
                                })
                        })
                    {
                        continue;
                    }
                    return Err(Error::Permission("Another task or Git operation is using this project. Wait for it to finish before sending a message.".into()));
                }
            }
        }
        next.last_writer_generation = next
            .last_writer_generation
            .checked_add(1)
            .ok_or_else(invalid)?;
        let generation = next.last_writer_generation;
        let token_scopes = scopes.clone();
        let run = DirectChatExecutionRun {
            id: run_id,
            project_id,
            leases: scopes
                .into_iter()
                .map(|scope| DurableWriterLease {
                    generation,
                    admitted_core_generation: session.generation(),
                    scope,
                    state: LeaseState::Held,
                })
                .collect(),
            finished: false,
            unknown: false,
            human_workspace,
            native_file_operation: matches!(kind, WriterKind::NativeFile),
        };
        next.direct_chat_runs.insert(run_id, run.clone());
        commit(
            &self.store,
            &gate,
            session,
            next,
            &Record {
                revision: 1,
                run: run.clone(),
            },
            &[NewEvent::new(
                RESERVATIONS,
                "directChatWriterReserved",
                serde_json::to_value(&run).map_err(persistence)?,
            )],
            &guards,
        )?;
        Ok(DirectChatWriter {
            run_id,
            root_path: root,
            generation,
            working_copy,
            core_instance: session.instance(),
            core_generation: session.generation(),
            scopes: token_scopes,
        })
    }

    /// Only the original native owner can report settlement. Set `settled` to
    /// false on lost process ownership, interrupted observation, or uncertainty.
    /// Such a reservation cannot later be released by retrying this call.
    pub fn finish_direct_chat_writer(
        &self,
        session: &CoreSession,
        writer: &DirectChatWriter,
        settled: bool,
    ) -> Result<()> {
        if writer.core_instance != session.instance()
            || writer.core_generation != session.generation()
        {
            return Err(invalid());
        }
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let mut next = ExecutionAuthority::new(&self.store).snapshot()?;
        validate_session(&next, session)?;
        let run = next
            .direct_chat_runs
            .get_mut(&writer.run_id)
            .ok_or_else(invalid)?;
        if run.leases.iter().any(|l| {
            l.generation != writer.generation
                || l.admitted_core_generation != writer.core_generation
        }) || !run
            .leases
            .iter()
            .any(|l| l.scope.canonical_path == writer.root_path)
        {
            return Err(invalid());
        }
        if run.finished {
            return if settled { Ok(()) } else { Err(invalid()) };
        }
        if run.unknown {
            return if !settled { Ok(()) } else { Err(invalid()) };
        }
        let prior = load(&self.store, writer.run_id)?.ok_or_else(invalid)?;
        for lease in &mut run.leases {
            if settled {
                lease.scope.verify()?;
            }
            lease.state = if settled {
                LeaseState::Released
            } else {
                LeaseState::ReconciliationRequired
            };
        }
        run.finished = settled;
        run.unknown = !settled;
        let record = Record {
            revision: prior.revision.checked_add(1).ok_or_else(invalid)?,
            run: run.clone(),
        };
        commit(&self.store, &gate, session, next, &record, &[], &[])
    }

    fn direct_chat_project(&self, project_id: Uuid, expected: u64) -> Result<crate::Project> {
        let snapshot = self.snapshot()?;
        let project = snapshot
            .project
            .ok_or_else(|| Error::InvalidState("Open a project first.".into()))?;
        if project.id != project_id.to_string() || snapshot.revision != expected {
            return Err(Error::InvalidState(
                "The selected project changed. Send your message again in the current project."
                    .into(),
            ));
        }
        Ok(project)
    }

    pub(crate) fn project_activity_writer(
        &self,
        session: &CoreSession,
        writer: &DirectChatWriter,
    ) -> Result<Uuid> {
        writer.verify()?;
        let state = ExecutionAuthority::new(&self.store).snapshot()?;
        validate_session(&state, session)?;
        let run = state
            .direct_chat_runs
            .get(&writer.run_id)
            .ok_or_else(invalid)?;
        if writer.core_instance != session.instance()
            || writer.core_generation != session.generation()
            || run.human_workspace
            || run.finished
            || run.unknown
            || run
                .leases
                .iter()
                .any(|l| l.generation != writer.generation || l.state != LeaseState::Held)
        {
            return Err(invalid());
        }
        Ok(run.project_id)
    }

    /// This private application namespace stores conversation text in the same
    /// encrypted database as existing project data. It is not a renderer API.
    pub fn read_direct_chat_journal(&self, session: &CoreSession) -> Result<Option<(u64, Value)>> {
        validate_session(&ExecutionAuthority::new(&self.store).snapshot()?, session)?;
        let record = self.store.load_projection(JOURNAL).map_err(persistence)?;
        record
            .map(|r| {
                bounded(&r.value)?;
                Ok((r.revision, r.value))
            })
            .transpose()
    }
    pub fn save_direct_chat_journal(
        &self,
        session: &CoreSession,
        expected_revision: u64,
        value: &Value,
    ) -> Result<u64> {
        bounded(value)?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let state = ExecutionAuthority::new(&self.store).snapshot()?;
        validate_session(&state, session)?;
        let result = self
            .store
            .commit_guarded_with_dispatch(
                &gate,
                JOURNAL,
                expected_revision,
                &format!("direct-chat-journal:{}", Uuid::new_v4()),
                value,
                &[],
                &[ProjectionGuard {
                    key: KEY.into(),
                    expected_revision: state.revision,
                }],
            )
            .map_err(persistence)?;
        Ok(result.revision)
    }
}
fn bounded(value: &Value) -> Result<()> {
    if serde_json::to_vec(value).map_err(persistence)?.len() > MAX_JOURNAL {
        return Err(Error::InvalidState(
            "Conversation history reached the local storage limit.".into(),
        ));
    }
    Ok(())
}
fn scopes(root: &Path) -> Result<Vec<PhysicalScope>> {
    let mut paths = BTreeSet::from([root.to_path_buf()]);
    // A project may be a normal folder or a subfolder inside a repository.
    let mut git_root = None;
    for ancestor in root.ancestors() {
        match std::fs::symlink_metadata(ancestor.join(".git")) {
            Ok(_) => {
                git_root = Some(ancestor);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(persistence(e)),
        }
    }
    if let Some(git_root) = git_root {
        let engine = GitEngine::discover().map_err(persistence)?;
        let repository = engine.open(git_root).map_err(persistence)?;
        paths.insert(repository.root().to_path_buf());
        paths.insert(repository.common_dir().to_path_buf());
        for copy in engine
            .status(&repository)
            .map_err(persistence)?
            .working_copies
        {
            let other = engine.open(Path::new(&copy.path)).map_err(persistence)?;
            if other.common_dir() != repository.common_dir() {
                return Err(invalid());
            }
            paths.insert(other.root().to_path_buf());
        }
    }
    if paths.len() > 128 {
        return Err(invalid());
    }
    paths
        .into_iter()
        .map(|p| PhysicalScope::observe(&p))
        .collect()
}
fn key(id: Uuid) -> String {
    format!("direct.chat.writer.v1.{id}")
}
fn load(store: &Store, id: Uuid) -> Result<Option<Record>> {
    let record = store.load_projection(&key(id)).map_err(persistence)?;
    record
        .map(|r| {
            let value: Record = serde_json::from_value(r.value).map_err(persistence)?;
            if value.revision != r.revision || value.run.id != id {
                return Err(invalid());
            }
            Ok(value)
        })
        .transpose()
}
fn commit(
    store: &Store,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    session: &CoreSession,
    mut next: ExecutionSnapshot,
    record: &Record,
    events: &[NewEvent],
    guards: &[ProjectionGuard],
) -> Result<()> {
    let previous = next.revision;
    next.revision = previous.checked_add(1).ok_or_else(invalid)?;
    let update = ProjectionUpdate {
        key: KEY.into(),
        expected_revision: previous,
        value: serde_json::to_value(StoredExecution {
            snapshot: next,
            digest: digest(&(
                "directChatWriter",
                session.instance(),
                session.generation(),
                record,
            ))?,
        })
        .map_err(persistence)?,
    };
    // Per-run records and reservation events have one exact project owner. The
    // execution aggregate is shared application bookkeeping; it is never
    // project-exclusive or evidence of complete project-content coverage.
    let mut inventory = codeswitch_storage::CommitInventory::project(
        &record.run.project_id.to_string(),
        events.len(),
    );
    inventory.companions.insert(
        KEY.into(),
        codeswitch_storage::InventoryAttribution {
            ownership: codeswitch_storage::InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        },
    );
    // This applies only to this fresh revision. Original generic receipts and
    // un-inventoried reservation events are neither rewritten nor backfilled.
    store
        .commit_with_inventory_with_dispatch(
            gate,
            &key(record.run.id),
            record.revision - 1,
            &format!("direct-chat-writer:{}:{}", record.run.id, record.revision),
            &serde_json::to_value(record).map_err(persistence)?,
            events,
            &[update],
            guards,
            &inventory,
        )
        .map_err(persistence)?;
    Ok(())
}
pub(crate) fn fence_restart(state: &mut ExecutionSnapshot) {
    for run in state.direct_chat_runs.values_mut().filter(|r| !r.finished) {
        run.unknown = true;
        for lease in &mut run.leases {
            lease.state = LeaseState::ReconciliationRequired;
        }
    }
}
// Store::replay caps each call at 1000 rows. Sequence paging preserves this
// domain's existing 4096-run bound; an overflow is an error, never a clipped
// complete reservation set. Snapshot callers retain their existing final
// execution-head comparison and mutation callers retain the dispatch guard.
fn reservation_events(store: &Store) -> Result<Vec<codeswitch_storage::EventRecord>> {
    let mut result = Vec::new();
    let mut after = 0;
    loop {
        let limit = (MAX_RUNS + 1 - result.len()).min(512);
        let page = store
            .replay(RESERVATIONS, after, limit)
            .map_err(persistence)?;
        if page.is_empty() {
            return Ok(result);
        }
        for event in page {
            if event.sequence <= after || event.project_id != RESERVATIONS {
                return Err(invalid());
            }
            after = event.sequence;
            result.push(event);
            if result.len() > MAX_RUNS {
                return Err(invalid());
            }
        }
    }
}
pub(crate) fn authenticate_reservations(store: &Store, state: &ExecutionSnapshot) -> Result<()> {
    let events = reservation_events(store)?;
    if events.len() > MAX_RUNS || events.len() != state.direct_chat_runs.len() {
        return Err(invalid());
    }
    let mut seen = BTreeSet::new();
    for event in events {
        let original: DirectChatExecutionRun =
            serde_json::from_value(event.payload).map_err(persistence)?;
        if event.kind != "directChatWriterReserved"
            || !seen.insert(original.id)
            || original.id.is_nil()
            || original.finished
            || original.unknown
            || original.leases.is_empty()
        {
            return Err(invalid());
        }
        let saved = load(store, original.id)?.ok_or_else(invalid)?;
        let current = state
            .direct_chat_runs
            .get(&original.id)
            .ok_or_else(invalid)?;
        if current.project_id != original.project_id
            || current.human_workspace != original.human_workspace
            || current.human_workspace != saved.run.human_workspace
            || current.native_file_operation != original.native_file_operation
            || current.native_file_operation != saved.run.native_file_operation
            || current.id != original.id
            || current.leases.len() != original.leases.len()
            || saved.run.leases.len() != original.leases.len()
            || current
                .leases
                .iter()
                .zip(&original.leases)
                .zip(&saved.run.leases)
                .any(|((a, b), c)| {
                    a.scope != b.scope
                        || a.scope != c.scope
                        || a.generation != b.generation
                        || a.generation != c.generation
                        || a.admitted_core_generation != b.admitted_core_generation
                        || a.admitted_core_generation != c.admitted_core_generation
                })
            || current.finished != saved.run.finished
            || current.project_id != saved.run.project_id
            || (current.finished
                && current
                    .leases
                    .iter()
                    .any(|l| l.state != LeaseState::Released))
            || (!current.finished
                && current
                    .leases
                    .iter()
                    .any(|l| l.state == LeaseState::Released))
            || (saved.run.unknown && !current.unknown)
            || (current.unknown
                && current
                    .leases
                    .iter()
                    .any(|l| l.state != LeaseState::ReconciliationRequired))
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn invalid() -> Error {
    Error::Permission("This coding task still owns its project or requires recovery.".into())
}

#[cfg(test)]
#[path = "direct_chat_tests.rs"]
mod tests;
