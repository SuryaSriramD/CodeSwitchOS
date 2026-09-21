//! Explicit exact dependency inputs and durable invalidation. Selection is not
//! consumption, permission, model delivery, validation or descendant quiescence.
use crate::{
    capture_archive::{CaptureArchiveService, CaptureRecord},
    execution::{self, CoreSession, ExecutionAuthority},
    plan_desktop::ProductionSelectionRequest,
    plans::{self, PlanRegistry, TeamPlanStatus},
    project_checks::{
        artifact_requests::ArtifactCheckPin, CheckProvenance, CheckProvenanceActor, CheckSource,
    },
    service::{CoordinatorService, PROJECTION_KEY},
    worker_artifact::authenticated_check_input,
    Error, Result,
};
use codeswitch_storage::{NewEvent, ProjectionGuard, Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[path = "artifact_dependencies_types.rs"]
mod types;
pub use types::*;
#[path = "artifact_dependencies_ledger.rs"]
mod ledger;
pub(crate) use ledger::{
    consumer_edge_id, domain as event_domain, edge_id, edge_key, read_head, read_receipt,
};

const MAX_REVISION: u64 = 9_007_199_254_740_991;
const MAX_RECORD: usize = 32 * 1024;
pub struct ArtifactDependencies<'a> {
    service: &'a CoordinatorService,
}
impl CoordinatorService {
    pub fn artifact_dependencies(&self) -> ArtifactDependencies<'_> {
        ArtifactDependencies { service: self }
    }
}
impl ArtifactDependencies<'_> {
    /// Explicit trusted Rust User action only. A supervisor proposal is not this
    /// authority boundary. No source filesystem/native/provider work occurs.
    pub fn change_user(
        &self,
        session: &CoreSession,
        command: &DependencyVersionCommand,
    ) -> Result<DependencyVersionReceipt> {
        validate_command(command)?;
        let store = &self.service.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        let mut guards = selected(self.service, session, &command.scope)?;
        let edge = edge_id(&command.scope);
        let prior = read_head(store, edge)?;
        if let Some(old) = read_receipt(store, edge, command.command_id)? {
            if json(&old.record.command)? != json(command)?
                || prior.as_ref().is_none_or(|p| {
                    p.record.revision < old.record.revision
                        || p.source.event_sequence < old.source.event_sequence
                })
            {
                return Err(invalid());
            }
            return Ok(old);
        }
        let actual = prior.as_ref().map_or(0, |p| p.record.revision);
        if actual != command.expected_revision {
            return Err(Error::StaleRevision {
                expected: command.expected_revision,
                actual,
            });
        }
        let revision = actual
            .checked_add(1)
            .filter(|r| *r <= MAX_REVISION)
            .ok_or_else(invalid)?;
        let (selection, artifact_source, state) = match &command.operation {
            DependencyVersionOperation::Select { artifact } => {
                let (source, source_guards) = authenticate_source(store, &command.scope, artifact)?;
                guards.extend(source_guards);
                let (job, job_guard) = self
                    .service
                    .assignment_workspaces()
                    .artifact_binding(session, source.job_id)?;
                let saved = authenticated_check_input(store, artifact.artifact_id)?;
                if immutable_job(&job)? != immutable_job(&saved.record.source.job)?
                    || job.request.assignment_id != command.scope.producer_assignment_id
                    || job.request.assignment_generation
                        != command.scope.producer_assignment_generation
                {
                    return Err(invalid());
                }
                guards.push(job_guard);
                (
                    DependencySelectionPin {
                        edge_id: edge,
                        revision,
                        command_id: command.command_id,
                        artifact: artifact.clone(),
                    },
                    source,
                    DependencyVersionState::Selected,
                )
            }
            DependencyVersionOperation::Withdraw { expected }
            | DependencyVersionOperation::Invalidate { expected, .. } => {
                let old = prior.as_ref().ok_or_else(invalid)?;
                if &old.record.selection != expected
                    || immutable_scope(&old.record.command.scope)?
                        != immutable_scope(&command.scope)?
                {
                    return Err(invalid());
                }
                (
                    expected.clone(),
                    old.record.artifact_source.clone(),
                    if matches!(
                        command.operation,
                        DependencyVersionOperation::Withdraw { .. }
                    ) {
                        DependencyVersionState::Withdrawn
                    } else {
                        DependencyVersionState::Invalidated
                    },
                )
            }
        };
        let record = DependencyVersionRecord {
            revision,
            edge_id: edge,
            command: command.clone(),
            selection,
            artifact_source,
            provenance: CheckProvenance {
                actor: CheckProvenanceActor::User,
                core_instance: session.instance(),
                core_generation: session.generation(),
            },
            state,
            execution_available: false,
        };
        ledger::commit(store, &gate, &record, &guards)
    }
    /// Original receipt lookup remains separate from selected-project mutation.
    pub fn receipt(
        &self,
        session: &CoreSession,
        command: &DependencyVersionCommand,
    ) -> Result<Option<DependencyVersionReceipt>> {
        validate_command(command)?;
        let store = &self.service.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        registered(
            self.service,
            session,
            command.scope.selection.expected_project_id,
        )?;
        let head = read_head(store, edge_id(&command.scope))?;
        let saved = read_receipt(store, edge_id(&command.scope), command.command_id)?;
        if let Some(saved) = &saved {
            if json(&saved.record.command)? != json(command)?
                || head.as_ref().is_none_or(|h| {
                    h.record.revision < saved.record.revision
                        || h.source.event_sequence < saved.source.event_sequence
                })
            {
                return Err(invalid());
            }
        }
        Ok(saved)
    }
    pub fn status(
        &self,
        session: &CoreSession,
        scope: &DependencyScope,
    ) -> Result<DependencyVersionView> {
        validate_scope(scope)?;
        let store = &self.service.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        registered(self.service, session, scope.selection.expected_project_id)?;
        let receipt = read_head(store, edge_id(scope))?;
        let selected_input_current = selected(self.service, session, scope).is_ok()
            && receipt
                .as_ref()
                .is_some_and(|r| current_selection(store, scope, &r.record.selection).is_ok());
        Ok(DependencyVersionView {
            receipt,
            selected_input_current,
            consumption_required: true,
            execution_available: false,
        })
    }
}

pub(crate) fn selected(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &DependencyScope,
) -> Result<Vec<ProjectionGuard>> {
    validate_scope(scope)?;
    let mut guards = vec![registered(
        service,
        session,
        scope.selection.expected_project_id,
    )?];
    let (selection, selected_guards) = service.selected_plan_bounded(&scope.selection)?;
    if selected_guards
        .iter()
        .find(|g| g.key == PROJECTION_KEY)
        .is_none_or(|g| g.expected_revision != scope.expected_project_revision)
    {
        return Err(invalid());
    }
    guards.extend(selected_guards);
    let team = PlanRegistry::new(&service.store)
        .snapshot(selection.team_id)?
        .ok_or_else(invalid)?;
    if team.revision != scope.expected_team_revision
        || team.project_id != selection.project_id
        || team.conversation_id != selection.conversation_id
        || team.supervisor_id != selection.supervisor_id
        || team.supervisor_provider != selection.supervisor_provider
    {
        return Err(invalid());
    }
    validate_plan(&team, scope)?;
    guards.push(ProjectionGuard {
        key: plans::projection_key(team.team_id),
        expected_revision: team.revision,
    });
    Ok(guards)
}
pub(crate) fn validate_plan(
    team: &crate::plans::TeamPlanSnapshot,
    scope: &DependencyScope,
) -> Result<()> {
    let plan = team
        .approved
        .as_ref()
        .filter(|_| team.status == TeamPlanStatus::Approved)
        .ok_or_else(invalid)?;
    let producer = plan
        .assignments
        .iter()
        .find(|a| {
            a.id == scope.producer_assignment_id
                && a.generation == scope.producer_assignment_generation
        })
        .ok_or_else(invalid)?;
    let consumer = plan
        .assignments
        .iter()
        .find(|a| {
            a.id == scope.consumer_assignment_id
                && a.generation == scope.consumer_assignment_generation
        })
        .ok_or_else(invalid)?;
    if team.team_id != scope.selection.expected_team_id
        || team.project_id != scope.selection.expected_project_id
        || plan.revision != scope.approved_plan_revision
        || plan.content_hash != scope.approved_plan_hash
        || plan.assignments.len() != 2
        || !producer.depends_on.is_empty()
        || consumer.depends_on != [producer.id]
    {
        return Err(invalid());
    }
    Ok(())
}
/// Caller holds the dispatch gate. Optional later artifact publication does not
/// change this selected version; exact edge change always fences the old pin.
pub(crate) fn current_selection(
    store: &Store,
    scope: &DependencyScope,
    expected: &DependencySelectionPin,
) -> Result<(DependencyJobInput, Vec<ProjectionGuard>)> {
    validate_scope(scope)?;
    validate_pin(expected)?;
    let head = read_head(store, edge_id(scope))?.ok_or_else(invalid)?;
    if head.record.state != DependencyVersionState::Selected
        || head.record.selection != *expected
        || immutable_scope(&head.record.command.scope)? != immutable_scope(scope)?
    {
        return Err(stale());
    }
    let team = PlanRegistry::new(store)
        .snapshot(scope.selection.expected_team_id)?
        .ok_or_else(invalid)?;
    validate_plan(&team, scope)?;
    let (source, mut guards) = authenticate_source(store, scope, &expected.artifact)?;
    if source != head.record.artifact_source {
        return Err(invalid());
    }
    guards.push(ProjectionGuard {
        key: edge_key(head.record.edge_id),
        expected_revision: head.record.revision,
    });
    guards.push(ProjectionGuard {
        key: plans::projection_key(team.team_id),
        expected_revision: team.revision,
    });
    Ok((
        DependencyJobInput {
            scope: scope.clone(),
            selected: expected.clone(),
            selection_source: head.source,
            artifact_source: source,
        },
        guards,
    ))
}
pub(crate) fn historical_input(
    store: &Store,
    input: &DependencyJobInput,
) -> Result<Vec<ProjectionGuard>> {
    validate_scope(&input.scope)?;
    validate_pin(&input.selected)?;
    let original = read_receipt(store, input.selected.edge_id, input.selected.command_id)?
        .ok_or_else(invalid)?;
    if original.record.state != DependencyVersionState::Selected
        || original.record.selection != input.selected
        || original.source != input.selection_source
        || original.record.artifact_source != input.artifact_source
        || immutable_scope(&original.record.command.scope)? != immutable_scope(&input.scope)?
    {
        return Err(invalid());
    }
    let head = read_head(store, input.selected.edge_id)?.ok_or_else(invalid)?;
    if head.record.revision < input.selected.revision
        || head.source.event_sequence < original.source.event_sequence
    {
        return Err(invalid());
    }
    let (source, guards) = authenticate_source(store, &input.scope, &input.selected.artifact)?;
    if source != input.artifact_source {
        return Err(invalid());
    }
    Ok(guards)
}
pub(crate) fn authenticate_source(
    store: &Store,
    scope: &DependencyScope,
    pin: &ArtifactCheckPin,
) -> Result<(DependencyArtifactSource, Vec<ProjectionGuard>)> {
    validate_artifact(pin)?;
    let input = authenticated_check_input(store, pin.artifact_id)?;
    let record = &input.record;
    let job = &record.source.job;
    if ArtifactCheckPin::from_record(record) != *pin
        || job.project_id != scope.selection.expected_project_id
        || job.team_id != scope.selection.expected_team_id
        || job.request.assignment_id != scope.producer_assignment_id
        || job.request.assignment_generation != scope.producer_assignment_generation
        || job.request.approved_plan_revision != scope.approved_plan_revision
        || job.request.approved_plan_hash != scope.approved_plan_hash
        || job.request.selection.expected_selection_revision
            != scope.selection.expected_selection_revision
        || job.workspace_id != record.source.allocation.binding.workspace_id
        || job.capture_id != record.source.allocation.capture_id
        || job.snapshot_id != record.source.allocation.snapshot_id
        || job.capture_digest != record.source.allocation.capture_digest
        || record.source.observation.conflicted_path_count != 0
        || record.execution_available
    {
        return Err(invalid());
    }
    let (capture, source) = baseline(store, job.capture_id)?;
    if capture.project_id != job.project_id
        || capture.snapshot_id != job.snapshot_id
        || capture.capture_digest != job.capture_digest
    {
        return Err(invalid());
    }
    let event = input.publication.events.first().ok_or_else(invalid)?;
    let mut guards = input.guards;
    guards.push(ProjectionGuard {
        key: format!("workspace.capture.v1.{}", capture.capture_id),
        expected_revision: capture.revision,
    });
    Ok((
        DependencyArtifactSource {
            publication: CheckSource {
                command_id: format!("artifact:{}:4", pin.artifact_id),
                event_id: event.id.clone(),
                event_sequence: event.sequence,
                revision: input.publication.result.revision,
            },
            job_id: job.job_id,
            workspace_id: job.workspace_id,
            baseline: DependencyBaseline {
                capture_id: capture.capture_id,
                revision: capture.revision,
                snapshot_id: capture.snapshot_id,
                capture_digest: capture.capture_digest,
                source,
            },
        },
        guards,
    ))
}
pub(crate) fn baseline(store: &Store, id: Uuid) -> Result<(CaptureRecord, CheckSource)> {
    let capture = CaptureArchiveService::new(store)
        .record(id)?
        .ok_or_else(invalid)?;
    let key = format!("workspace.capture.v1.{id}");
    let projection = store
        .load_projection(&key)
        .map_err(persist)?
        .ok_or_else(invalid)?;
    let command = store
        .latest_command_id(&key)
        .map_err(persist)?
        .ok_or_else(invalid)?;
    let evidence = store
        .load_command_evidence(&key, &command)
        .map_err(persist)?
        .ok_or_else(invalid)?;
    let event = evidence.events.first().ok_or_else(invalid)?;
    if capture.revision != 1
        || projection.revision != 1
        || evidence.result.revision != 1
        || evidence.result.duplicate
        || evidence.projection != projection.value
        || evidence.projection.get("capture") != Some(&json(&capture)?)
        || evidence.events.len() != 1
        || event.project_id != capture.project_id.to_string()
        || event.kind != "baselineCaptured"
        || event.payload["captureId"] != json(&id)?
        || event.payload["snapshotId"] != capture.snapshot_id
        || event.payload["captureDigest"] != capture.capture_digest
    {
        return Err(invalid());
    }
    Ok((
        capture,
        CheckSource {
            command_id: command,
            event_id: event.id.clone(),
            event_sequence: event.sequence,
            revision: 1,
        },
    ))
}
fn registered(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<ProjectionGuard> {
    let state = ExecutionAuthority::new(&service.store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
        || project.is_nil()
        || !service
            .project_catalog(session)?
            .projects
            .iter()
            .any(|p| p.id == project.to_string())
    {
        return Err(invalid());
    }
    Ok(ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: state.revision,
    })
}
pub(crate) fn immutable_scope(scope: &DependencyScope) -> Result<Value> {
    let mut scope = scope.clone();
    scope.expected_project_revision = 1;
    scope.expected_team_revision = 1;
    json(&scope)
}
fn validate_scope(scope: &DependencyScope) -> Result<()> {
    if [
        scope.selection.expected_project_id,
        scope.selection.expected_team_id,
        scope.producer_assignment_id,
        scope.consumer_assignment_id,
    ]
    .iter()
    .any(Uuid::is_nil)
        || scope.producer_assignment_id == scope.consumer_assignment_id
        || !hash(&scope.approved_plan_hash)
        || [
            scope.selection.expected_selection_revision,
            scope.expected_project_revision,
            scope.expected_team_revision,
            scope.approved_plan_revision,
            scope.producer_assignment_generation,
            scope.consumer_assignment_generation,
        ]
        .iter()
        .any(|n| *n == 0 || *n > MAX_REVISION)
    {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) fn validate_artifact(pin: &ArtifactCheckPin) -> Result<()> {
    if pin.artifact_id.is_nil()
        || !(1..=64).contains(&pin.revision)
        || [
            &pin.snapshot_id,
            &pin.capture_digest,
            &pin.archive_digest,
            &pin.working_tree_digest,
        ]
        .iter()
        .any(|h| !hash(h))
    {
        return Err(invalid());
    }
    Ok(())
}
fn validate_pin(pin: &DependencySelectionPin) -> Result<()> {
    validate_artifact(&pin.artifact)?;
    if pin.edge_id.is_nil()
        || pin.command_id.is_nil()
        || pin.revision == 0
        || pin.revision > MAX_REVISION
    {
        return Err(invalid());
    }
    Ok(())
}
fn validate_command(command: &DependencyVersionCommand) -> Result<()> {
    validate_scope(&command.scope)?;
    if command.command_id.is_nil() || command.expected_revision >= MAX_REVISION {
        return Err(invalid());
    }
    match &command.operation {
        DependencyVersionOperation::Select { artifact } => validate_artifact(artifact)?,
        DependencyVersionOperation::Withdraw { expected }
        | DependencyVersionOperation::Invalidate { expected, .. } => {
            validate_pin(expected)?;
            if expected.edge_id != edge_id(&command.scope) {
                return Err(invalid());
            }
        }
    }
    bounded(command, MAX_RECORD)
}
fn source_valid(source: &CheckSource) -> Result<()> {
    if source.command_id.is_empty()
        || source.command_id.len() > 256
        || source.event_sequence == 0
        || source.revision == 0
        || source.event_id.len() > 36
        || Uuid::parse_str(&source.event_id).is_err()
    {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) fn bounded(value: &impl Serialize, limit: usize) -> Result<()> {
    struct Counter {
        size: usize,
        limit: usize,
    }
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.size = self
                .size
                .checked_add(bytes.len())
                .filter(|n| *n <= self.limit)
                .ok_or_else(|| std::io::Error::other("Bounded dependency metadata"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(&mut Counter { size: 0, limit }, value).map_err(|_| invalid())
}
pub(crate) fn json(value: &impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(persist)
}
fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub(crate) fn invalid() -> Error {
    Error::InvalidState(
        "Dependency input or original receipt is unavailable or inconsistent".into(),
    )
}
pub(crate) fn stale() -> Error {
    Error::Permission("Required dependency is stale, withdrawn or invalidated; refresh its exact input before new dependent work".into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn immutable_job(job: &crate::workspace_jobs::WorkspacePreparationView) -> Result<Value> {
    let mut job = job.clone();
    job.revision = 1;
    job.stage = crate::workspace_jobs::WorkspacePreparationStage::Journaled;
    job.status = crate::workspace_jobs::WorkspacePreparationStatus::Pending;
    json(&job)
}

pub(crate) fn projection(
    store: &Store,
    key: &str,
) -> Result<Option<codeswitch_storage::Projection>> {
    #[cfg(test)]
    if let Some((_, value)) =
        hooks::PROJECTION.with_borrow(|slot| slot.as_ref().filter(|(name, _)| name == key).cloned())
    {
        return Ok(value);
    }
    store.load_projection(key).map_err(persist)
}

#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::{Cell, RefCell};
    thread_local! { pub static LOST_ACK: Cell<bool> = const { Cell::new(false) }; pub static MISSING_RECEIPT: Cell<Option<uuid::Uuid>> = const { Cell::new(None) }; pub static PROJECTION: RefCell<Option<(String, Option<codeswitch_storage::Projection>)>> = const { RefCell::new(None) }; }
}
