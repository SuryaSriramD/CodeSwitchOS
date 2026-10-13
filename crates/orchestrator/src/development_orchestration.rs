//! Durable development scheduling and shared context, separate from execution authority.
//!
//! A scheduling claim never permits model execution, filesystem writes, or Git mutations.
//! A future runner adapter must independently acquire qualified runtime and writer authority.
//! This module never launches, retries, releases writers, or reconstructs an execution owner.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    service::CoordinatorService,
    source_control::ScmScope,
    Error, Provider, Result,
};
use codeswitch_storage::{redact_text, CommitInventory, NewEvent, ProjectionGuard};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};
use uuid::Uuid;

const MAX_TASKS: usize = 256;
const MAX_CONTEXT: usize = 512;
const MAX_READY_BATCH: usize = 8;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevelopmentScope {
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevelopmentTaskInput {
    pub id: Uuid,
    pub title: String,
    pub instructions: String,
    pub parent_task_id: Option<Uuid>,
    pub depends_on: Vec<Uuid>,
    pub provider: Provider,
    pub working_copy_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DevelopmentTaskStatus {
    Queued,
    Reserved,
    StopRequested,
    Completed,
    Failed,
    Stopped,
    RecoveryRequired,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevelopmentTask {
    #[serde(flatten)]
    pub input: DevelopmentTaskInput,
    pub working_copy_path: String,
    pub status: DevelopmentTaskStatus,
    pub progress: String,
    pub attempt_id: Option<Uuid>,
    pub context_cursor: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DevelopmentProvenance {
    User,
    Scheduler,
    Task { task_id: Uuid, attempt_id: Uuid },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevelopmentContext {
    pub sequence: u64,
    pub task_id: Option<Uuid>,
    pub provenance: DevelopmentProvenance,
    pub text: String,
    pub recorded_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevelopmentGraph {
    pub scope: DevelopmentScope,
    pub revision: u64,
    pub tasks: Vec<DevelopmentTask>,
    pub last_sequence: u64,
    pub context: Vec<DevelopmentContext>,
    /// Scheduling records are not executable run permissions.
    pub execution_available: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevelopmentContextPage {
    pub entries: Vec<DevelopmentContext>,
    pub next_cursor: u64,
    pub latest_cursor: u64,
    pub truncated: bool,
    pub has_more: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum DevelopmentOperation {
    AddTasks {
        tasks: Vec<DevelopmentTaskInput>,
    },
    RequestStop {
        task_id: Uuid,
    },
    AppendContext {
        task_id: Option<Uuid>,
        text: String,
    },
    /// Records interrupted scheduling attempts; never clears execution leases.
    RecoverInterrupted,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevelopmentCommand {
    pub command_id: String,
    pub scope: DevelopmentScope,
    pub expected_revision: u64,
    pub operation: DevelopmentOperation,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Attempt {
    task_id: Uuid,
    id: Uuid,
    core_instance: Uuid,
    core_generation: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    graph: DevelopmentGraph,
    attempts: Vec<Attempt>,
    digest: String,
}

/// An original native scheduler's bookkeeping handle. Not serializable or clonable.
/// It does not carry a provider admission, writer lease, or permission to execute.
#[derive(Debug)]
pub struct DevelopmentTaskClaim {
    scope: DevelopmentScope,
    project_root: String,
    attempt: Attempt,
}
impl DevelopmentTaskClaim {
    pub fn task_id(&self) -> Uuid {
        self.attempt.task_id
    }
    pub fn attempt_id(&self) -> Uuid {
        self.attempt.id
    }
}

/// Trusted adapter observations, never accepted from the renderer as execution proof.
#[derive(Debug)]
pub enum DevelopmentTaskReport {
    Progress {
        text: String,
        observed_context_cursor: u64,
    },
    Completed {
        summary: String,
    },
    Failed {
        reason: String,
    },
    Stopped {
        summary: String,
    },
    OutcomeUnknown {
        reason: String,
    },
}

impl CoordinatorService {
    pub fn development_graph(
        &self,
        session: &CoreSession,
        scope: &DevelopmentScope,
    ) -> Result<DevelopmentGraph> {
        check_scope(self, session, scope)?;
        let mut record = load(self, scope)?;
        // Reads expose stale claims as recovery required without writing or replaying them.
        fence(&mut record, session);
        check_scope(self, session, scope)?;
        Ok(record.graph)
    }

    pub fn development_ready_tasks(
        &self,
        session: &CoreSession,
        scope: &DevelopmentScope,
        limit: usize,
    ) -> Result<Vec<DevelopmentTask>> {
        check_limit(limit, MAX_READY_BATCH)?;
        let graph = self.development_graph(session, scope)?;
        Ok(ready(&graph, limit))
    }

    pub fn development_context(
        &self,
        session: &CoreSession,
        scope: &DevelopmentScope,
        after_sequence: u64,
        limit: usize,
    ) -> Result<DevelopmentContextPage> {
        let graph = self.development_graph(session, scope)?;
        context_page(&graph, after_sequence, limit)
    }

    pub fn update_development_graph(
        &self,
        session: &CoreSession,
        command: &DevelopmentCommand,
    ) -> Result<DevelopmentGraph> {
        if command.command_id.is_empty() || command.command_id.len() > 128 {
            return Err(input("Invalid development command identity."));
        }
        check_scope(self, session, &command.scope)?;
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(command).map_err(persist)?)
        );
        if let Some(receipt) = self
            .store
            .load_command_projection(&key(&command.scope), &command.command_id)
            .map_err(persist)?
        {
            let mut receipt: Record = serde_json::from_value(receipt).map_err(persist)?;
            if receipt.digest != digest {
                return Err(input(
                    "Development command identity was already used for another request.",
                ));
            }
            fence(&mut receipt, session);
            return Ok(receipt.graph);
        }
        let mut record = load(self, &command.scope)?;
        if record.graph.revision != command.expected_revision {
            return Err(Error::StaleRevision {
                expected: command.expected_revision,
                actual: record.graph.revision,
            });
        }
        let old_sequence = record.graph.last_sequence;
        fence(&mut record, session);
        match &command.operation {
            DevelopmentOperation::AddTasks { tasks } => {
                if tasks.is_empty()
                    || tasks.len() > 64
                    || record.graph.tasks.len() + tasks.len() > MAX_TASKS
                {
                    return Err(input(
                        "Add between 1 and 64 tasks; each project supports at most 256 tasks.",
                    ));
                }
                for task in tasks {
                    validate_input(task)?;
                    if record
                        .graph
                        .tasks
                        .iter()
                        .any(|saved| saved.input.id == task.id)
                    {
                        return Err(input("Development task identity already exists."));
                    }
                    let path = resolve_copy(self, session, &command.scope, &task.working_copy_id)?;
                    let mut task = task.clone();
                    task.title = redact_text(&task.title);
                    task.instructions = redact_text(&task.instructions);
                    record.graph.tasks.push(DevelopmentTask {
                        input: task,
                        working_copy_path: path,
                        status: DevelopmentTaskStatus::Queued,
                        progress: String::new(),
                        attempt_id: None,
                        context_cursor: 0,
                    });
                }
                validate_graph(&record.graph)?;
                append(
                    &mut record.graph,
                    None,
                    DevelopmentProvenance::User,
                    "Development tasks added.",
                )?;
            }
            DevelopmentOperation::RequestStop { task_id } => {
                let task = task_mut(&mut record.graph, *task_id)?;
                task.status = match task.status {
                    DevelopmentTaskStatus::Queued => DevelopmentTaskStatus::Stopped,
                    DevelopmentTaskStatus::Reserved => DevelopmentTaskStatus::StopRequested,
                    DevelopmentTaskStatus::StopRequested | DevelopmentTaskStatus::Stopped => {
                        task.status.clone()
                    }
                    _ => {
                        return Err(input(
                            "This task has already finished or requires recovery.",
                        ))
                    }
                };
                append(&mut record.graph, Some(*task_id), DevelopmentProvenance::User, "Stop requested. A running adapter must settle its own process and writer ownership.")?;
            }
            DevelopmentOperation::AppendContext { task_id, text } => {
                if let Some(id) = task_id {
                    task_mut(&mut record.graph, *id)?;
                }
                append(
                    &mut record.graph,
                    *task_id,
                    DevelopmentProvenance::User,
                    text,
                )?;
            }
            DevelopmentOperation::RecoverInterrupted => {
                append(&mut record.graph, None, DevelopmentProvenance::Scheduler, "Interrupted scheduling attempts fenced. Execution ownership remains unchanged.")?;
            }
        }
        record.digest = digest;
        commit(
            self,
            session,
            &command.scope,
            record,
            &command.command_id,
            old_sequence,
        )
    }

    /// Reserves a bounded set of dependency-ready tasks once. Claims are never reconstructed
    /// from receipts. The caller must still pass runtime qualification and writer admission.
    pub fn reserve_development_tasks(
        &self,
        session: &CoreSession,
        scope: &DevelopmentScope,
        expected_revision: u64,
        limit: usize,
    ) -> Result<Vec<DevelopmentTaskClaim>> {
        check_limit(limit, MAX_READY_BATCH)?;
        check_scope(self, session, scope)?;
        let mut record = load(self, scope)?;
        if record.graph.revision != expected_revision {
            return Err(Error::StaleRevision {
                expected: expected_revision,
                actual: record.graph.revision,
            });
        }
        fence(&mut record, session);
        let selected = ready(&record.graph, limit);
        if selected.is_empty() {
            return Ok(vec![]);
        }
        let old_sequence = record.graph.last_sequence;
        let project_root = self
            .snapshot()?
            .project
            .ok_or_else(|| input("Open a project first."))?
            .root_path;
        let mut claims = Vec::new();
        for task in selected {
            // Physical paths are revalidated at admission by the actual runner. This verifies
            // only that the scheduler's current binding still resolves to the same copy.
            if resolve_copy(self, session, scope, &task.input.working_copy_id)?
                != task.working_copy_path
            {
                return Err(input("Task working copy changed. Create a new bound task."));
            }
            let attempt = Attempt {
                task_id: task.input.id,
                id: Uuid::new_v4(),
                core_instance: session.instance(),
                core_generation: session.generation(),
            };
            let saved = task_mut(&mut record.graph, task.input.id)?;
            saved.status = DevelopmentTaskStatus::Reserved;
            saved.attempt_id = Some(attempt.id);
            record.attempts.push(attempt.clone());
            append(
                &mut record.graph,
                Some(task.input.id),
                DevelopmentProvenance::Scheduler,
                "Task reserved for scheduling. Runtime and workspace admission are still required.",
            )?;
            claims.push(DevelopmentTaskClaim {
                scope: scope.clone(),
                project_root: project_root.clone(),
                attempt,
            });
        }
        record.digest = String::new();
        commit(
            self,
            session,
            scope,
            record,
            &Uuid::new_v4().to_string(),
            old_sequence,
        )?;
        Ok(claims)
    }

    pub fn report_development_task(
        &self,
        session: &CoreSession,
        claim: &DevelopmentTaskClaim,
        report: DevelopmentTaskReport,
    ) -> Result<DevelopmentGraph> {
        claim_guards(self, session, claim)?;
        if claim.attempt.core_instance != session.instance()
            || claim.attempt.core_generation != session.generation()
        {
            return Err(input("The original scheduling owner is no longer active."));
        }
        let mut record = load(self, &claim.scope)?;
        let old_sequence = record.graph.last_sequence;
        if !record.attempts.iter().any(|a| {
            a.id == claim.attempt.id
                && a.task_id == claim.attempt.task_id
                && a.core_instance == session.instance()
                && a.core_generation == session.generation()
        }) {
            return Err(input("Scheduling attempt does not match this owner."));
        }
        let task = task_mut(&mut record.graph, claim.task_id())?;
        if task.attempt_id != Some(claim.attempt_id())
            || !matches!(
                task.status,
                DevelopmentTaskStatus::Reserved | DevelopmentTaskStatus::StopRequested
            )
        {
            return Err(input(
                "Scheduling attempt is settled or fenced; it cannot be replayed.",
            ));
        }
        let text = match report {
            DevelopmentTaskReport::Progress {
                text,
                observed_context_cursor,
            } => {
                if observed_context_cursor < task.context_cursor
                    || observed_context_cursor > old_sequence
                {
                    return Err(input("Invalid task context cursor."));
                }
                task.context_cursor = observed_context_cursor;
                task.progress = safe_text(&text, 4000)?;
                text
            }
            DevelopmentTaskReport::Completed { summary } => {
                if task.status == DevelopmentTaskStatus::StopRequested {
                    return Err(input(
                        "Stop requested; report stopped or an unknown outcome.",
                    ));
                }
                task.status = DevelopmentTaskStatus::Completed;
                summary
            }
            DevelopmentTaskReport::Failed { reason } => {
                task.status = DevelopmentTaskStatus::Failed;
                reason
            }
            DevelopmentTaskReport::Stopped { summary } => {
                task.status = DevelopmentTaskStatus::Stopped;
                summary
            }
            DevelopmentTaskReport::OutcomeUnknown { reason } => {
                task.status = DevelopmentTaskStatus::RecoveryRequired;
                reason
            }
        };
        append(
            &mut record.graph,
            Some(claim.task_id()),
            DevelopmentProvenance::Task {
                task_id: claim.task_id(),
                attempt_id: claim.attempt_id(),
            },
            &text,
        )?;
        record.digest = String::new();
        commit_with_guards(
            self,
            &claim.scope,
            record,
            &Uuid::new_v4().to_string(),
            old_sequence,
            &claim_guards(self, session, claim)?,
        )
    }

    /// A retained adapter can inspect peer progress after the user navigates elsewhere.
    /// Context is project-scoped data and never grants another task's permissions.
    pub fn development_task_context(
        &self,
        session: &CoreSession,
        claim: &DevelopmentTaskClaim,
        after_sequence: u64,
        limit: usize,
    ) -> Result<DevelopmentContextPage> {
        claim_guards(self, session, claim)?;
        let record = load(self, &claim.scope)?;
        let page = context_page(&record.graph, after_sequence, limit)?;
        claim_guards(self, session, claim)?;
        Ok(page)
    }
}

fn key(scope: &DevelopmentScope) -> String {
    format!("development.graph.v1.{}", scope.expected_project_id)
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn input(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn check_limit(value: usize, maximum: usize) -> Result<()> {
    if value == 0 || value > maximum {
        Err(input(
            "Requested development page or batch exceeds its limit.",
        ))
    } else {
        Ok(())
    }
}
fn safe_text(value: &str, limit: usize) -> Result<String> {
    if value.trim().is_empty() || value.len() > limit || value.contains('\0') {
        return Err(input(
            "Development text is empty or exceeds its supported limit.",
        ));
    }
    Ok(redact_text(value))
}

fn check_scope(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &DevelopmentScope,
) -> Result<u64> {
    let current = ExecutionAuthority::new(&service.store).snapshot()?;
    if current.core_instance != Some(session.instance())
        || current.core_generation != session.generation()
    {
        return Err(Error::Permission(
            "Core ownership changed. Reopen the development view.".into(),
        ));
    }
    let state = service.snapshot()?;
    if scope.expected_project_id.is_nil()
        || state.revision != scope.expected_project_revision
        || state.project.as_ref().map(|p| p.id.as_str())
            != Some(scope.expected_project_id.to_string().as_str())
    {
        return Err(Error::Permission(
            "Selected project changed. Refresh development tasks.".into(),
        ));
    }
    Ok(current.revision)
}

fn load(service: &CoordinatorService, scope: &DevelopmentScope) -> Result<Record> {
    match service
        .store
        .load_projection(&key(scope))
        .map_err(persist)?
    {
        Some(value) => {
            let mut record: Record = serde_json::from_value(value.value).map_err(persist)?;
            if record.graph.revision != value.revision
                || record.graph.scope.expected_project_id != scope.expected_project_id
                || record.graph.execution_available
            {
                return Err(persist(
                    "Development graph identity or revision is invalid.",
                ));
            }
            record.graph.scope = scope.clone();
            Ok(record)
        }
        None => Ok(Record {
            graph: DevelopmentGraph {
                scope: scope.clone(),
                revision: 0,
                tasks: vec![],
                last_sequence: 0,
                context: vec![],
                execution_available: false,
            },
            attempts: vec![],
            digest: String::new(),
        }),
    }
}

fn commit(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &DevelopmentScope,
    record: Record,
    command_id: &str,
    old_sequence: u64,
) -> Result<DevelopmentGraph> {
    let core_revision = check_scope(service, session, scope)?;
    commit_with_guards(
        service,
        scope,
        record,
        command_id,
        old_sequence,
        &[
            ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: core_revision,
            },
            ProjectionGuard {
                key: crate::service::PROJECTION_KEY.into(),
                expected_revision: scope.expected_project_revision,
            },
        ],
    )
}

fn claim_guards(
    service: &CoordinatorService,
    session: &CoreSession,
    claim: &DevelopmentTaskClaim,
) -> Result<Vec<ProjectionGuard>> {
    let core = ExecutionAuthority::new(&service.store).snapshot()?;
    if claim.attempt.core_instance != session.instance()
        || claim.attempt.core_generation != session.generation()
    {
        return Err(Error::Permission(
            "Original development owner is no longer active.".into(),
        ));
    }
    if core.core_instance != Some(session.instance())
        || core.core_generation != session.generation()
    {
        return Err(Error::Permission(
            "Original development owner was fenced by startup.".into(),
        ));
    }
    let catalog = service.project_catalog(session)?;
    if !catalog.projects.iter().any(|project| {
        project.id == claim.scope.expected_project_id.to_string()
            && project.root_path == claim.project_root
    }) {
        return Err(Error::Permission(
            "The scheduling owner's registered project binding changed.".into(),
        ));
    }
    // Catalog reads include a legacy selected project until its first navigation migration.
    // Guard both records, but never require the originally selected project to stay visible.
    Ok(vec![
        ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: core.revision,
        },
        ProjectionGuard {
            key: crate::service::projects::KEY.into(),
            expected_revision: catalog.revision,
        },
        ProjectionGuard {
            key: crate::service::PROJECTION_KEY.into(),
            expected_revision: catalog.project_revision,
        },
    ])
}

fn commit_with_guards(
    service: &CoordinatorService,
    scope: &DevelopmentScope,
    mut record: Record,
    command_id: &str,
    old_sequence: u64,
    guards: &[ProjectionGuard],
) -> Result<DevelopmentGraph> {
    let expected = record.graph.revision;
    record.graph.revision = expected
        .checked_add(1)
        .ok_or_else(|| input("Development revision exhausted."))?;
    let events: Vec<_> = record
        .graph
        .context
        .iter()
        .filter(|e| e.sequence > old_sequence)
        .map(|e| {
            NewEvent::new(
                format!("development:{}", scope.expected_project_id),
                "developmentContext",
                serde_json::to_value(e).expect("context serializes"),
            )
        })
        .collect();
    service
        .store
        .commit_with_inventory(
            &key(scope),
            expected,
            command_id,
            &serde_json::to_value(&record).map_err(persist)?,
            &events,
            &[],
            guards,
            &CommitInventory::project(&scope.expected_project_id.to_string(), events.len()),
        )
        .map_err(persist)?;
    Ok(record.graph)
}

fn resolve_copy(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &DevelopmentScope,
    id: &str,
) -> Result<String> {
    if id == "original" {
        let project = service
            .snapshot()?
            .project
            .ok_or_else(|| input("Open a project first."))?;
        let path = Path::new(&project.root_path)
            .canonicalize()
            .map_err(persist)?;
        if !path.is_dir() {
            return Err(input("Project folder is unavailable."));
        }
        return Ok(path.to_string_lossy().into_owned());
    }
    let status = service.source_control_status(
        session,
        &ScmScope {
            expected_project_id: scope.expected_project_id,
            expected_project_revision: scope.expected_project_revision,
            repository_id: id.into(),
        },
    )?;
    status
        .git
        .working_copies
        .into_iter()
        .find(|copy| copy.id == id)
        .map(|copy| copy.path)
        .ok_or_else(|| input("Working copy is not registered to this project."))
}

fn validate_input(task: &DevelopmentTaskInput) -> Result<()> {
    safe_text(&task.title, 240)?;
    safe_text(&task.instructions, 16000)?;
    if task.id.is_nil()
        || task.parent_task_id == Some(task.id)
        || task.parent_task_id.is_some_and(|id| id.is_nil())
        || task.working_copy_id.is_empty()
        || task.working_copy_id.len() > 256
        || task.working_copy_id.contains('\0')
        || task.depends_on.len() > 64
        || task.depends_on.contains(&task.id)
        || task.depends_on.iter().any(|id| id.is_nil())
        || task.depends_on.iter().collect::<BTreeSet<_>>().len() != task.depends_on.len()
    {
        return Err(input("Invalid task identity, dependency or working copy."));
    }
    Ok(())
}

fn validate_graph(graph: &DevelopmentGraph) -> Result<()> {
    let ids: BTreeSet<_> = graph.tasks.iter().map(|task| task.input.id).collect();
    for task in &graph.tasks {
        if task.input.depends_on.iter().any(|id| !ids.contains(id))
            || task
                .input
                .parent_task_id
                .is_some_and(|id| !ids.contains(&id))
        {
            return Err(input(
                "Task dependencies and lead tasks must belong to this project graph.",
            ));
        }
    }
    for parent_links in [false, true] {
        let mut complete = BTreeSet::new();
        loop {
            let old = complete.len();
            for task in &graph.tasks {
                let ready = if parent_links {
                    task.input
                        .parent_task_id
                        .is_none_or(|id| complete.contains(&id))
                } else {
                    task.input.depends_on.iter().all(|id| complete.contains(id))
                };
                if ready {
                    complete.insert(task.input.id);
                }
            }
            if complete.len() == graph.tasks.len() {
                break;
            }
            if complete.len() == old {
                return Err(input(
                    "Task dependencies and lead relationships must not contain cycles.",
                ));
            }
        }
    }
    Ok(())
}

fn task_mut(graph: &mut DevelopmentGraph, id: Uuid) -> Result<&mut DevelopmentTask> {
    graph
        .tasks
        .iter_mut()
        .find(|task| task.input.id == id)
        .ok_or_else(|| input("Development task does not belong to this project."))
}

fn append(
    graph: &mut DevelopmentGraph,
    task_id: Option<Uuid>,
    provenance: DevelopmentProvenance,
    text: &str,
) -> Result<()> {
    let text = safe_text(text, 4000)?;
    graph.last_sequence = graph
        .last_sequence
        .checked_add(1)
        .ok_or_else(|| input("Context sequence exhausted."))?;
    graph.context.push(DevelopmentContext {
        sequence: graph.last_sequence,
        task_id,
        provenance,
        text,
        recorded_at: chrono::Utc::now().to_rfc3339(),
    });
    if graph.context.len() > MAX_CONTEXT {
        graph.context.drain(..graph.context.len() - MAX_CONTEXT);
    }
    Ok(())
}

fn context_page(
    graph: &DevelopmentGraph,
    after_sequence: u64,
    limit: usize,
) -> Result<DevelopmentContextPage> {
    check_limit(limit, 100)?;
    if after_sequence > graph.last_sequence {
        return Err(input("Context cursor is ahead of this project."));
    }
    let entries: Vec<_> = graph
        .context
        .iter()
        .filter(|entry| entry.sequence > after_sequence)
        .take(limit)
        .cloned()
        .collect();
    let next_cursor = entries
        .last()
        .map_or(after_sequence, |entry| entry.sequence);
    Ok(DevelopmentContextPage {
        truncated: graph
            .context
            .first()
            .is_some_and(|entry| after_sequence.saturating_add(1) < entry.sequence),
        has_more: next_cursor < graph.last_sequence,
        latest_cursor: graph.last_sequence,
        next_cursor,
        entries,
    })
}

fn fence(record: &mut Record, session: &CoreSession) {
    for task in &mut record.graph.tasks {
        if matches!(
            task.status,
            DevelopmentTaskStatus::Reserved | DevelopmentTaskStatus::StopRequested
        ) && record.attempts.iter().any(|a| {
            a.task_id == task.input.id
                && (a.core_instance != session.instance()
                    || a.core_generation != session.generation())
        }) {
            task.status = DevelopmentTaskStatus::RecoveryRequired;
        }
    }
}

fn ready(graph: &DevelopmentGraph, limit: usize) -> Vec<DevelopmentTask> {
    let completed: BTreeSet<_> = graph
        .tasks
        .iter()
        .filter(|t| t.status == DevelopmentTaskStatus::Completed)
        .map(|t| t.input.id)
        .collect();
    let mut occupied: Vec<&Path> = graph
        .tasks
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                DevelopmentTaskStatus::Reserved
                    | DevelopmentTaskStatus::StopRequested
                    | DevelopmentTaskStatus::RecoveryRequired
            )
        })
        .map(|t| Path::new(&t.working_copy_path))
        .collect();
    let mut selected = vec![];
    for task in &graph.tasks {
        let path = Path::new(&task.working_copy_path);
        if task.status == DevelopmentTaskStatus::Queued
            && task
                .input
                .depends_on
                .iter()
                .all(|id| completed.contains(id))
            && !occupied
                .iter()
                .any(|other| path.starts_with(other) || other.starts_with(path))
        {
            selected.push(task.clone());
            occupied.push(path);
            if selected.len() == limit {
                break;
            }
        }
    }
    selected
}

#[cfg(test)]
#[path = "development_orchestration_tests.rs"]
mod tests;
