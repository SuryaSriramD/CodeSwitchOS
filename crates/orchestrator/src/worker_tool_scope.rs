//! Explicit User tool scope. Real conditional policy, never native qualification.
use crate::{
    admission::{AdmissionService, AdmittedAttempt},
    connections::{self, ConnectionStatus},
    execution::{self, CoreSession, ExecutionAuthority},
    plans::{self, PlanRegistry, TeamPlanStatus},
    service::CoordinatorService,
    tool_approvals::{PriorUserToolScope, WorkspaceCommandCapability, WorkspaceFileCapability},
    workspace_jobs::{authenticated_tool_scope_job, ToolScopeJob, WorkspacePreparationStatus},
    Error, Result,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::{CommitInventory, NewEvent, ProjectionGuard, ProjectionUpdate, Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const MAX_REV: u64 = 9_007_199_254_740_991;
const REQUEST_BYTES: usize = 16_384;
const RECEIPT_BYTES: usize = 32_768;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerToolScopeContextRequest {
    pub job_id: Uuid,
    pub expected_job_revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerToolScopeIdentity {
    pub job_id: Uuid,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub team_id: Uuid,
    pub workspace_id: Uuid,
    pub capture_id: Uuid,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub assignment_id: Uuid,
    pub assignment_generation: u64,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    pub provider: ProviderKind,
    pub original_job_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerToolScopeBinding {
    pub identity: WorkerToolScopeIdentity,
    pub observed_job_revision: u64,
    pub project_revision: u64,
    pub selection_revision: u64,
    pub team_revision: u64,
    pub account_binding_id: Option<Uuid>,
    pub account_generation: Option<u64>,
    pub admission_policy_revision: Option<u64>,
    pub digest: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerToolScopeRules {
    pub commands: Option<WorkspaceCommandCapability>,
    #[serde(deserialize_with = "strict_file_capability")]
    pub file_changes: Option<WorkspaceFileCapability>,
}
fn strict_file_capability<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<WorkspaceFileCapability>, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Strict {
        allowed: Vec<crate::tool_approvals::FileMutation>,
        max_files: usize,
        max_total_diff_bytes: usize,
    }
    let Some(raw) = Option::<Strict>::deserialize(d)? else {
        return Ok(None);
    };
    let allowed: std::collections::BTreeSet<_> = raw.allowed.iter().copied().collect();
    if raw.allowed.is_empty()
        || raw.allowed.len() > 3
        || raw.allowed.iter().copied().ne(allowed.iter().copied())
    {
        return Err(serde::de::Error::custom(
            "File mutations must be unique and canonical",
        ));
    }
    Ok(Some(WorkspaceFileCapability {
        allowed,
        max_files: raw.max_files,
        max_total_diff_bytes: raw.max_total_diff_bytes,
    }))
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WorkerToolScopeOperation {
    Set { rules: WorkerToolScopeRules },
    Revoke,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetWorkerToolScope {
    pub command_id: Uuid,
    pub binding: WorkerToolScopeBinding,
    pub expected_revision: u64,
    pub operation: WorkerToolScopeOperation,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerToolScopeSource {
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub revision: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerToolScopeState {
    Active,
    Revoked,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerToolScopeRecord {
    pub scope_id: Uuid,
    pub revision: u64,
    pub request: SetWorkerToolScope,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub state: WorkerToolScopeState,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerToolScopeReceipt {
    pub record: WorkerToolScopeRecord,
    pub source: WorkerToolScopeSource,
    pub digest: String,
    pub duplicate: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerToolScopeContext {
    pub request: WorkerToolScopeContextRequest,
    pub identity: WorkerToolScopeIdentity,
    pub binding: Option<WorkerToolScopeBinding>,
    pub project_name: String,
    pub conversation_title: String,
    pub assignment_title: String,
    pub current: Option<WorkerToolScopeReceipt>,
    pub save_available: bool,
    pub revoke_available: bool,
    pub unavailable_reason: Option<String>,
    pub qualification_available: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerToolScopeHistoryRequest {
    pub job_id: Uuid,
    pub after: Option<String>,
    pub limit: usize,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerToolScopeHistoryPage {
    pub request: WorkerToolScopeHistoryRequest,
    pub identity: WorkerToolScopeIdentity,
    pub items: Vec<WorkerToolScopeReceipt>,
    pub next_cursor: Option<String>,
    pub historical_data_only: bool,
    pub execution_available: bool,
}
/// Inert serialized source pin. Every positive use reopens the original evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerToolScopePin {
    pub scope_id: Uuid,
    pub revision: u64,
    pub digest: String,
    pub source: WorkerToolScopeSource,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InputPin {
    key: String,
    revision: u64,
    digest: String,
    latest: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    assignment_title: String,
    record: WorkerToolScopeRecord,
    inputs: Vec<InputPin>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    job_id: Uuid,
    workspace_id: Uuid,
    upper: u64,
    upper_digest: String,
    after: u64,
}

pub struct WorkerToolScopeService<'a> {
    coordinator: &'a CoordinatorService,
}
impl CoordinatorService {
    pub fn worker_tool_scope(&self) -> WorkerToolScopeService<'_> {
        WorkerToolScopeService { coordinator: self }
    }
}
fn invalid() -> Error {
    Error::Persistence("Worker tool scope evidence is missing or inconsistent".into())
}
fn changed() -> Error {
    Error::Permission("Worker tool scope inputs changed; refresh the exact job".into())
}
fn persist(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}
fn json(v: &impl Serialize) -> Result<Value> {
    serde_json::to_value(v).map_err(persist)
}
fn digest(v: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).map_err(persist)?)
    ))
}
fn bounded(v: &impl Serialize, max: usize) -> Result<()> {
    if serde_json::to_vec(v).map_err(persist)?.len() > max {
        Err(invalid())
    } else {
        Ok(())
    }
}
fn key(workspace: Uuid) -> String {
    format!("worker.tool-scope.v1.{workspace}")
}
fn version_key(workspace: Uuid, revision: u64) -> String {
    format!("worker.tool-scope-version.v1.{workspace}.{revision}")
}
fn command(workspace: Uuid, id: Uuid) -> String {
    format!("worker-tool-scope:{workspace}:{id}")
}
fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn safe(v: u64) -> bool {
    (1..=MAX_REV).contains(&v)
}
fn text(s: &str) -> String {
    let s = codeswitch_storage::redact_text(s);
    let mut end = s.len().min(256);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}
fn core(store: &Store, session: &CoreSession) -> Result<ProjectionGuard> {
    let s = ExecutionAuthority::new(store).snapshot()?;
    if s.core_instance != Some(session.instance()) || s.core_generation != session.generation() {
        return Err(changed());
    }
    Ok(ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: s.revision,
    })
}
fn identity(job: &ToolScopeJob, provider: ProviderKind) -> WorkerToolScopeIdentity {
    let j = &job.view;
    let r = &j.request;
    WorkerToolScopeIdentity {
        job_id: j.job_id,
        project_id: j.project_id,
        conversation_id: job.conversation_id,
        team_id: j.team_id,
        workspace_id: j.workspace_id,
        capture_id: j.capture_id,
        snapshot_id: j.snapshot_id.clone(),
        capture_digest: j.capture_digest.clone(),
        assignment_id: r.assignment_id,
        assignment_generation: r.assignment_generation,
        approved_plan_revision: r.approved_plan_revision,
        approved_plan_hash: r.approved_plan_hash.clone(),
        provider,
        original_job_digest: job.original_digest.clone(),
    }
}
fn binding_digest(b: &WorkerToolScopeBinding) -> Result<String> {
    let mut b = b.clone();
    b.digest.clear();
    digest(&b)
}
impl SetWorkerToolScope {
    /// Pure bounded input validation; no current authority or persistence claim.
    pub fn validate_shape(&self) -> Result<()> {
        validate_request(self)
    }
}
fn validate_request(r: &SetWorkerToolScope) -> Result<()> {
    bounded(r, REQUEST_BYTES)?;
    let b = &r.binding;
    let i = &b.identity;
    if r.command_id.is_nil()
        || r.expected_revision >= MAX_REV
        || [
            i.job_id,
            i.project_id,
            i.conversation_id,
            i.team_id,
            i.workspace_id,
            i.capture_id,
            i.assignment_id,
        ]
        .iter()
        .any(Uuid::is_nil)
        || ![
            i.assignment_generation,
            i.approved_plan_revision,
            b.observed_job_revision,
            b.project_revision,
            b.selection_revision,
            b.team_revision,
        ]
        .into_iter()
        .all(safe)
        || ![
            &i.snapshot_id,
            &i.capture_digest,
            &i.approved_plan_hash,
            &i.original_job_digest,
            &b.digest,
        ]
        .into_iter()
        .all(|s| hash(s))
        || b.digest != binding_digest(b)?
        || b.account_binding_id.is_some() != b.account_generation.is_some()
        || b.account_binding_id.is_some_and(|id| id.is_nil())
        || b.account_generation.is_some_and(|v| !safe(v))
        || b.admission_policy_revision.is_some_and(|v| !safe(v))
    {
        return Err(invalid());
    }
    if let WorkerToolScopeOperation::Set { rules } = &r.operation {
        if r.expected_revision >= MAX_REV - 1
            || rules.commands.is_none() && rules.file_changes.is_none()
            || rules
                .commands
                .as_ref()
                .is_some_and(|c| !(1..=32768).contains(&c.max_command_bytes))
            || rules.file_changes.as_ref().is_some_and(|f| {
                f.allowed.is_empty()
                    || !(1..=32).contains(&f.max_files)
                    || !(1..=32768).contains(&f.max_total_diff_bytes)
            })
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn validate_saved(s: &Saved) -> Result<()> {
    bounded(s, RECEIPT_BYTES)?;
    validate_request(&s.record.request)?;
    let r = &s.record;
    if r.scope_id != r.request.binding.identity.workspace_id
        || r.revision != r.request.expected_revision + 1
        || r.core_instance.is_nil()
        || !safe(r.core_generation)
        || r.state
            != match r.request.operation {
                WorkerToolScopeOperation::Set { .. } => WorkerToolScopeState::Active,
                WorkerToolScopeOperation::Revoke => WorkerToolScopeState::Revoked,
            }
        || s.assignment_title.len() > 256
        || s.inputs.len() != 4
        || s.inputs.iter().any(|p| {
            p.key.len() > 160
                || p.revision > MAX_REV
                || !hash(&p.digest)
                || p.latest.as_ref().is_some_and(|v| v.len() > 256)
        })
    {
        return Err(invalid());
    }
    Ok(())
}
fn original(
    store: &Store,
    workspace: Uuid,
    id: Uuid,
) -> Result<Option<(Saved, WorkerToolScopeReceipt)>> {
    let evidence = store
        .load_command_evidence(&key(workspace), &command(workspace, id))
        .map_err(persist)?;
    #[cfg(test)]
    let evidence = tests::original_evidence(evidence);
    let Some(e) = evidence else {
        return Ok(None);
    };
    bounded(&e.projection, RECEIPT_BYTES)?;
    let s: Saved = serde_json::from_value(e.projection.clone()).map_err(persist)?;
    validate_saved(&s)?;
    let r = &s.record;
    let event = e.events.first().ok_or_else(invalid)?;
    if r.scope_id != workspace
        || r.request.command_id != id
        || e.result.revision != r.revision
        || e.events.len() != 1
        || event.project_id != key(workspace)
        || event.kind != "workerToolScopeChanged"
        || event.payload != e.projection
        || !safe(event.sequence)
        || Uuid::parse_str(&event.id)
            .ok()
            .is_none_or(|id| id.is_nil() || id.to_string() != event.id)
    {
        return Err(invalid());
    }
    let job = authenticated_tool_scope_job(store, r.request.binding.identity.job_id)?;
    if identity(&job, r.request.binding.identity.provider) != r.request.binding.identity {
        return Err(invalid());
    }
    let version = store
        .load_projection(&version_key(workspace, r.revision))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    if version.revision != 1 || version.value != e.projection {
        return Err(invalid());
    }
    let receipt = WorkerToolScopeReceipt {
        record: r.clone(),
        source: WorkerToolScopeSource {
            command_id: command(workspace, id),
            event_id: event.id.clone(),
            event_sequence: event.sequence,
            revision: r.revision,
        },
        digest: digest(&s)?,
        duplicate: false,
        execution_available: false,
    };
    Ok(Some((s, receipt)))
}
fn head(store: &Store, workspace: Uuid) -> Result<Option<(Saved, WorkerToolScopeReceipt)>> {
    let p = store.load_projection(&key(workspace)).map_err(persist)?;
    let latest = store.latest_command_id(&key(workspace)).map_err(persist)?;
    let Some(p) = p else {
        if latest.is_some()
            || !store
                .command_ids_with_prefix(&format!("worker-tool-scope:{workspace}:"), 1)
                .map_err(persist)?
                .is_empty()
            || !store
                .replay(&key(workspace), 0, 1)
                .map_err(persist)?
                .is_empty()
        {
            return Err(invalid());
        }
        return Ok(None);
    };
    bounded(&p.value, RECEIPT_BYTES)?;
    let s: Saved = serde_json::from_value(p.value.clone()).map_err(persist)?;
    validate_saved(&s)?;
    if p.revision != s.record.revision
        || latest.as_deref() != Some(command(workspace, s.record.request.command_id).as_str())
    {
        return Err(invalid());
    }
    let (saved, receipt) =
        original(store, workspace, s.record.request.command_id)?.ok_or_else(invalid)?;
    if json(&saved)? != p.value
        || !store
            .replay(&key(workspace), receipt.source.event_sequence, 1)
            .map_err(persist)?
            .is_empty()
    {
        return Err(invalid());
    }
    Ok(Some((saved, receipt)))
}
fn version(
    store: &Store,
    workspace: Uuid,
    revision: u64,
) -> Result<(Saved, WorkerToolScopeReceipt)> {
    let p = store
        .load_projection(&version_key(workspace, revision))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    bounded(&p.value, RECEIPT_BYTES)?;
    let s: Saved = serde_json::from_value(p.value).map_err(persist)?;
    if p.revision != 1 || s.record.revision != revision {
        return Err(invalid());
    }
    original(store, workspace, s.record.request.command_id)?.ok_or_else(invalid)
}
fn input_pin(store: &Store, key: &str) -> Result<InputPin> {
    let p = store.load_projection(key).map_err(persist)?;
    Ok(InputPin {
        key: key.into(),
        revision: p.as_ref().map_or(0, |p| p.revision),
        digest: digest(&p.as_ref().map(|p| &p.value))?,
        latest: store.latest_command_id(key).map_err(persist)?,
    })
}
struct Fresh {
    assignment_title: String,
    binding: WorkerToolScopeBinding,
    inputs: Vec<InputPin>,
    guards: Vec<ProjectionGuard>,
}
fn fresh(
    service: &CoordinatorService,
    session: &CoreSession,
    job: &ToolScopeJob,
) -> Result<Option<Fresh>> {
    let store = &service.store;
    let mut guards = vec![core(store, session)?, job.guard.clone()];
    let j = &job.view;
    if j.originating_core != session.instance()
        || j.originating_generation != session.generation()
        || matches!(
            j.status,
            WorkspacePreparationStatus::OwnerEnded
                | WorkspacePreparationStatus::ReconciliationRequired
        )
        || service
            .snapshot()?
            .project
            .as_ref()
            .is_none_or(|p| p.id != j.project_id.to_string())
    {
        return Ok(None);
    }
    let (_, project) =
        crate::service::projects::authenticated_current_project(store, j.project_id)?;
    let Some((selected, selection_guard, _)) =
        service.authenticated_plan_selection(j.project_id)?
    else {
        return Ok(None);
    };
    let Some(team) = PlanRegistry::new(store).authenticated_snapshot(j.team_id)? else {
        return Ok(None);
    };
    let Some(plan) = team
        .approved
        .as_ref()
        .filter(|_| team.status == TeamPlanStatus::Approved)
    else {
        return Ok(None);
    };
    let Some(assignment) = plan.assignments.iter().find(|a| {
        a.id == j.request.assignment_id && a.generation == j.request.assignment_generation
    }) else {
        return Ok(None);
    };
    if selected.team_id != j.team_id
        || selected.conversation_id != job.conversation_id
        || team.project_id != j.project_id
        || team.conversation_id != job.conversation_id
        || plan.revision != j.request.approved_plan_revision
        || plan.content_hash != j.request.approved_plan_hash
    {
        return Ok(None);
    }
    // Creation authenticated the exact selected capture; keep its immutable job identity.
    crate::workspace_jobs::authenticated_job_input(store, j)?;
    let connections = connections::load_registry(store)?;
    let account = connections
        .connections
        .iter()
        .find(|c| c.provider == assignment.provider && c.status == ConnectionStatus::Connected);
    let admission = AdmissionService::new(store).snapshot()?;
    let policy = admission.policies.get(&j.project_id);
    let mut binding = WorkerToolScopeBinding {
        identity: identity(job, assignment.provider),
        observed_job_revision: j.revision,
        project_revision: project.expected_revision,
        selection_revision: selected.revision,
        team_revision: team.revision,
        account_binding_id: account
            .map(|a| Uuid::parse_str(&a.id).map_err(|_| invalid()))
            .transpose()?,
        account_generation: account.map(|a| a.generation),
        admission_policy_revision: policy.map(|p| p.revision),
        digest: String::new(),
    };
    binding.digest = binding_digest(&binding)?;
    let inputs = [
        crate::service::PROJECTION_KEY.to_owned(),
        selection_guard.key,
        format!("desktop.conversations.v1.{}", j.project_id),
        plans::projection_key(j.team_id),
    ]
    .iter()
    .map(|k| input_pin(store, k))
    .collect::<Result<Vec<_>>>()?;
    guards.extend(inputs.iter().map(|p| ProjectionGuard {
        key: p.key.clone(),
        expected_revision: p.revision,
    }));
    guards.extend([
        ProjectionGuard {
            key: connections::KEY.into(),
            expected_revision: connections.revision,
        },
        ProjectionGuard {
            key: crate::admission::KEY.into(),
            expected_revision: admission.revision,
        },
    ]);
    Ok(Some(Fresh {
        assignment_title: text(&assignment.title),
        binding,
        inputs,
        guards: crate::worker_repository_input::unique_guards(guards)?,
    }))
}
impl WorkerToolScopeService<'_> {
    fn store(&self) -> &Store {
        &self.coordinator.store
    }
    pub fn context(
        &self,
        session: &CoreSession,
        request: &WorkerToolScopeContextRequest,
    ) -> Result<WorkerToolScopeContext> {
        if request.job_id.is_nil() || !safe(request.expected_job_revision) {
            return Err(invalid());
        }
        let _gate = self.store().dispatch_guard().map_err(persist)?;
        core(self.store(), session)?;
        let job = authenticated_tool_scope_job(self.store(), request.job_id)?;
        if job.view.revision != request.expected_job_revision {
            return Err(changed());
        }
        let saved = head(self.store(), job.view.workspace_id)?;
        let team = PlanRegistry::new(self.store())
            .authenticated_snapshot(job.view.team_id)?
            .ok_or_else(invalid)?;
        let provider = saved
            .as_ref()
            .map(|(_, r)| r.record.request.binding.identity.provider)
            .or_else(|| {
                team.assignment_history
                    .get(&job.view.request.assignment_id)
                    .map(|a| a.provider)
            })
            .ok_or_else(invalid)?;
        let identity = identity(&job, provider);
        let saved_assignment_title = saved.as_ref().map(|(s, _)| s.assignment_title.clone());
        let current = saved.map(|(_, r)| r);
        if current
            .as_ref()
            .is_some_and(|r| r.record.request.binding.identity != identity)
        {
            return Err(invalid());
        }
        let current_inputs = fresh(self.coordinator, session, &job)?;
        let assignment_title = saved_assignment_title
            .or_else(|| current_inputs.as_ref().map(|f| f.assignment_title.clone()))
            .unwrap_or_else(|| format!("Assignment {}", identity.assignment_id));
        let binding = current_inputs.map(|v| v.binding).filter(|_| {
            current
                .as_ref()
                .is_none_or(|r| r.record.revision < MAX_REV - 1)
        });
        let save_available = binding.is_some();
        let revoke_available = current.as_ref().is_some_and(|r| {
            r.record.state == WorkerToolScopeState::Active && r.record.revision < MAX_REV
        });
        let app = self.coordinator.snapshot()?;
        let project_name = app
            .project
            .as_ref()
            .filter(|p| p.id == identity.project_id.to_string())
            .map_or_else(
                || format!("Project {}", identity.project_id),
                |p| text(&p.name),
            );
        let output=WorkerToolScopeContext {request:request.clone(),identity,binding,project_name,conversation_title:format!("Conversation {}",job.conversation_id),assignment_title,current,save_available,revoke_available,
            unavailable_reason:(!save_available).then(||"Current job inputs no longer permit a new scope; original saved scope can still be revoked.".into()),qualification_available:false,execution_available:false};
        bounded(&output, 65_536)?;
        Ok(output)
    }
    pub fn receipt(
        &self,
        session: &CoreSession,
        request: &SetWorkerToolScope,
    ) -> Result<Option<WorkerToolScopeReceipt>> {
        validate_request(request)?;
        let _gate = self.store().dispatch_guard().map_err(persist)?;
        core(self.store(), session)?;
        let original = self.original_request(request)?;
        if original.is_none() {
            let job = authenticated_tool_scope_job(self.store(), request.binding.identity.job_id)?;
            if identity(&job, request.binding.identity.provider) != request.binding.identity {
                return Err(invalid());
            }
            head(self.store(), job.view.workspace_id)?;
            if let Some(v) = self
                .store()
                .load_projection(&version_key(
                    job.view.workspace_id,
                    request.expected_revision + 1,
                ))
                .map_err(persist)?
            {
                bounded(&v.value, RECEIPT_BYTES)?;
                let saved: Saved = serde_json::from_value(v.value).map_err(persist)?;
                if saved.record.request.command_id == request.command_id {
                    return Err(invalid());
                }
            }
        }
        Ok(original)
    }
    fn original_request(
        &self,
        request: &SetWorkerToolScope,
    ) -> Result<Option<WorkerToolScopeReceipt>> {
        let Some((_, mut receipt)) = original(
            self.store(),
            request.binding.identity.workspace_id,
            request.command_id,
        )?
        else {
            return Ok(None);
        };
        receipt.duplicate = true;
        if json(&receipt.record.request)? != json(request)? {
            return Err(Error::WorkerToolScopeConflict {
                original: Box::new(receipt),
            });
        }
        Ok(Some(receipt))
    }
    pub fn current(
        &self,
        session: &CoreSession,
        job_id: Uuid,
    ) -> Result<Option<WorkerToolScopeReceipt>> {
        if job_id.is_nil() {
            return Err(invalid());
        }
        let _gate = self.store().dispatch_guard().map_err(persist)?;
        core(self.store(), session)?;
        let job = authenticated_tool_scope_job(self.store(), job_id)?;
        let result = head(self.store(), job.view.workspace_id)?.map(|(_, r)| r);
        if result.as_ref().is_some_and(|r| {
            r.record.request.binding.identity
                != identity(&job, r.record.request.binding.identity.provider)
        }) {
            return Err(invalid());
        }
        Ok(result)
    }
    pub fn set_user(
        &self,
        session: &CoreSession,
        request: &SetWorkerToolScope,
    ) -> Result<WorkerToolScopeReceipt> {
        validate_request(request)?;
        let gate = self.store().dispatch_guard().map_err(persist)?;
        let core_guard = core(self.store(), session)?;
        // Exact original ACK precedes current eligibility and current head/CAS.
        if let Some(old) = self.original_request(request)? {
            return Ok(old);
        }
        let job = authenticated_tool_scope_job(self.store(), request.binding.identity.job_id)?;
        if request.binding.identity != identity(&job, request.binding.identity.provider) {
            return Err(invalid());
        }
        let old = head(self.store(), job.view.workspace_id)?;
        if old.as_ref().map_or(0, |(_, r)| r.record.revision) != request.expected_revision {
            return Err(changed());
        }
        let (inputs, guards, state, assignment_title) = match &request.operation {
            WorkerToolScopeOperation::Set { .. } => {
                let current = fresh(self.coordinator, session, &job)?.ok_or_else(changed)?;
                if current.binding != request.binding {
                    return Err(changed());
                }
                (
                    current.inputs,
                    current.guards,
                    WorkerToolScopeState::Active,
                    current.assignment_title,
                )
            }
            WorkerToolScopeOperation::Revoke => {
                let (old, _) = old.as_ref().ok_or_else(changed)?;
                if old.record.state != WorkerToolScopeState::Active
                    || old.record.request.binding != request.binding
                {
                    return Err(changed());
                }
                (
                    old.inputs.clone(),
                    vec![core_guard, job.guard.clone()],
                    WorkerToolScopeState::Revoked,
                    old.assignment_title.clone(),
                )
            }
        };
        let saved = Saved {
            assignment_title,
            record: WorkerToolScopeRecord {
                scope_id: job.view.workspace_id,
                revision: request.expected_revision + 1,
                request: request.clone(),
                core_instance: session.instance(),
                core_generation: session.generation(),
                state,
            },
            inputs,
        };
        validate_saved(&saved)?;
        let value = json(&saved)?;
        let version = version_key(saved.record.scope_id, saved.record.revision);
        let mut inventory = CommitInventory::project(&job.view.project_id.to_string(), 1);
        inventory
            .companions
            .insert(version.clone(), inventory.primary.clone());
        #[cfg(test)]
        tests::commit_point("before")?;
        self.store()
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(saved.record.scope_id),
                request.expected_revision,
                &command(saved.record.scope_id, request.command_id),
                &value,
                &[NewEvent::new(
                    key(saved.record.scope_id),
                    "workerToolScopeChanged",
                    value.clone(),
                )],
                &[ProjectionUpdate {
                    key: version,
                    expected_revision: 0,
                    value: value.clone(),
                }],
                &guards,
                &inventory,
            )
            .map_err(persist)?;
        #[cfg(test)]
        tests::commit_point("after")?;
        original(self.store(), saved.record.scope_id, request.command_id)?
            .map(|(_, r)| r)
            .ok_or_else(invalid)
    }
    pub fn history(
        &self,
        session: &CoreSession,
        request: &WorkerToolScopeHistoryRequest,
    ) -> Result<WorkerToolScopeHistoryPage> {
        if request.job_id.is_nil()
            || !(1..=16).contains(&request.limit)
            || request.after.as_ref().is_some_and(|c| c.len() > 2048)
        {
            return Err(invalid());
        }
        let _gate = self.store().dispatch_guard().map_err(persist)?;
        core(self.store(), session)?;
        let job = authenticated_tool_scope_job(self.store(), request.job_id)?;
        let head = head(self.store(), job.view.workspace_id)?;
        let provider = head
            .as_ref()
            .map(|(_, r)| r.record.request.binding.identity.provider)
            .or_else(|| {
                PlanRegistry::new(self.store())
                    .authenticated_snapshot(job.view.team_id)
                    .ok()
                    .flatten()
                    .and_then(|t| {
                        t.assignment_history
                            .get(&job.view.request.assignment_id)
                            .map(|a| a.provider)
                    })
            })
            .ok_or_else(invalid)?;
        let identity = identity(&job, provider);
        let mut cursor = if let Some(after) = &request.after {
            let cursor: Cursor = serde_json::from_str(after).map_err(|_| invalid())?;
            if cursor.job_id != request.job_id
                || cursor.workspace_id != job.view.workspace_id
                || !safe(cursor.upper)
                || cursor.after >= cursor.upper
                || !hash(&cursor.upper_digest)
                || head
                    .as_ref()
                    .is_none_or(|(_, r)| r.record.revision < cursor.upper)
            {
                return Err(invalid());
            }
            let (_, original) = version(self.store(), cursor.workspace_id, cursor.upper)?;
            if original.digest != cursor.upper_digest {
                return Err(invalid());
            }
            cursor
        } else {
            Cursor {
                job_id: request.job_id,
                workspace_id: job.view.workspace_id,
                upper: head.as_ref().map_or(0, |(_, r)| r.record.revision),
                upper_digest: head
                    .as_ref()
                    .map_or_else(String::new, |(_, r)| r.digest.clone()),
                after: 0,
            }
        };
        let mut items = Vec::new();
        while cursor.after < cursor.upper && items.len() < request.limit {
            cursor.after += 1;
            let (_, receipt) = version(self.store(), cursor.workspace_id, cursor.after)?;
            if receipt.record.request.binding.identity != identity {
                return Err(invalid());
            }
            items.push(receipt);
        }
        let next_cursor = if cursor.after < cursor.upper {
            Some(serde_json::to_string(&cursor).map_err(persist)?)
        } else {
            None
        };
        let output = WorkerToolScopeHistoryPage {
            request: request.clone(),
            identity,
            items,
            next_cursor,
            historical_data_only: true,
            execution_available: false,
        };
        bounded(&output, 524_288)?;
        Ok(output)
    }
}

/// Called only while the actual original managed dispatch gate remains held.
/// Returned data is not an owner; missing, legacy, stale or conditional scope denies.
pub(crate) fn current_for_attempt(
    store: &Store,
    attempt: &AdmittedAttempt,
) -> Result<(WorkerToolScopePin, PriorUserToolScope)> {
    let workspace = attempt.managed_workspace.as_ref().ok_or_else(changed)?;
    let (saved, receipt) = head(store, workspace.binding.workspace_id)?.ok_or_else(changed)?;
    let b = &saved.record.request.binding;
    let i = &b.identity;
    let WorkerToolScopeOperation::Set { rules } = &saved.record.request.operation else {
        return Err(changed());
    };
    let execution = ExecutionAuthority::new(store).snapshot()?;
    let run = execution
        .runs
        .get(&attempt.subject.run_id())
        .ok_or_else(changed)?;
    let supervisor = run.bindings.supervisor.as_ref().ok_or_else(changed)?;
    if saved.record.state != WorkerToolScopeState::Active
        || i.project_id != attempt.project_id
        || i.conversation_id != attempt.conversation_id
        || i.assignment_id != run.bindings.assignment_id
        || i.assignment_generation != run.bindings.assignment_generation
        || i.team_id != supervisor.team_id
        || i.approved_plan_revision != supervisor.approved_plan_revision
        || i.snapshot_id != workspace.snapshot_id
        || i.capture_digest != workspace.capture_digest
        || workspace.binding.project_id != i.project_id.to_string()
        || workspace.binding.assignment_id.as_deref() != Some(i.assignment_id.to_string().as_str())
        || b.account_binding_id != Some(attempt.connection.id)
        || b.account_generation != Some(attempt.connection.generation)
        || i.provider != attempt.connection.provider
        || b.admission_policy_revision != Some(attempt.policy_revision)
    {
        return Err(changed());
    }
    let job = authenticated_tool_scope_job(store, i.job_id)?;
    if job.view.volume_id != workspace.volume_id
        || job.view.originating_core != attempt.core_instance
        || job.view.originating_generation != attempt.core_generation
    {
        return Err(changed());
    }
    if matches!(
        job.view.status,
        WorkspacePreparationStatus::OwnerEnded | WorkspacePreparationStatus::ReconciliationRequired
    ) {
        return Err(changed());
    }
    // Desktop navigation was checked at explicit save. It is not a live
    // worker permission: authenticate the original team's current plan instead.
    let team = PlanRegistry::new(store)
        .authenticated_snapshot(i.team_id)?
        .ok_or_else(changed)?;
    let plan = team
        .approved
        .as_ref()
        .filter(|_| team.status == TeamPlanStatus::Approved)
        .ok_or_else(changed)?;
    if team.project_id != i.project_id
        || team.conversation_id != i.conversation_id
        || plan.revision != i.approved_plan_revision
        || plan.content_hash != i.approved_plan_hash
        || !plan.assignments.iter().any(|a| {
            a.id == i.assignment_id
                && a.generation == i.assignment_generation
                && a.provider == i.provider
        })
    {
        return Err(changed());
    }
    let registry = connections::load_registry(store)?;
    if !registry.connections.iter().any(|c| {
        c.id == attempt.connection.id.to_string()
            && c.generation == attempt.connection.generation
            && c.provider == i.provider
            && c.status == ConnectionStatus::Connected
    }) || AdmissionService::new(store)
        .snapshot()?
        .policies
        .get(&i.project_id)
        .is_none_or(|p| Some(p.revision) != b.admission_policy_revision)
    {
        return Err(changed());
    }
    let pin = WorkerToolScopePin {
        scope_id: receipt.record.scope_id,
        revision: receipt.record.revision,
        digest: receipt.digest,
        source: receipt.source,
    };
    Ok((
        pin.clone(),
        PriorUserToolScope {
            id: pin.scope_id,
            revision: pin.revision,
            evidence_id: Uuid::parse_str(&pin.source.event_id).map_err(|_| invalid())?,
            commands: rules.commands.clone(),
            file_changes: rules.file_changes.clone(),
        },
    ))
}

#[cfg(test)]
#[path = "worker_tool_scope_tests.rs"]
mod tests;
