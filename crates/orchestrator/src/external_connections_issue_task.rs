//! An original issue-to-copy task. Saved records are provenance only: they
//! cannot recreate its live consent, materializer, writer or provider owner.
use super::{
    broker::{ActionPhase, BrokerStop},
    broker_journal,
    grant::BrokerSource,
    journal, persistence, publication, unavailable, Result,
};
use crate::{
    execution::CoreSession,
    project_lifecycle::{active_project_fence, ActiveProjectFence},
    service::CoordinatorService,
    working_copy::{ResolvedWorkingCopy, WorkingCopyBinding},
    Provider,
};
use codeswitch_storage::{DispatchGuard, ProjectionGuard};
use codeswitch_workspace::{
    agent_copy::AgentBaseline,
    source_control::{GitLaunchObservation, NativeGitRead},
    VolumeCancellation, VolumeOperationOptions,
};
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Arc};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueTaskSelection {
    pub project: Uuid,
    pub project_revision: u64,
    pub issue_action: Uuid,
    pub provider: Provider,
    pub title: String,
    pub instructions: String,
}
impl IssueTaskSelection {
    fn validate(&self) -> Result<()> {
        if self.project.is_nil()
            || self.issue_action.is_nil()
            || self.project_revision == 0
            || self.title.trim().is_empty()
            || self.title.len() > 240
            || self.title.chars().any(char::is_control)
            || self.instructions.trim().is_empty()
            || self.instructions.len() > 16 * 1024
            || self
                .instructions
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err(unavailable());
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IssueTaskPhase {
    CopyIntent,
    Prepared,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueTaskView {
    pub original: Uuid,
    pub project: Uuid,
    pub revision: u64,
    pub phase: IssueTaskPhase,
    pub issue_action: Uuid,
    pub issue_number: u64,
    pub owner: String,
    pub repository: String,
    pub provider: Provider,
    pub title: String,
    pub instructions: String,
    pub copy_id: String,
    pub baseline: String,
    pub source_commit: String,
    pub prepared_copy: Option<WorkingCopyBinding>,
    pub baseline_commit: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    format: u32,
    selection: IssueTaskSelection,
    view: IssueTaskView,
    session: Uuid,
    issue_digest: String,
    source: WorkingCopyBinding,
    lifecycle_generation: u64,
    guards: Vec<ProjectionGuard>,
}
/// Only the actual live broker can provide this context. It contains no token
/// getter, network client, writer lease, deserializer or historical constructor.
pub struct NativeIssueContext {
    source: Arc<BrokerSource>,
    session: Uuid,
    broker_stop: BrokerStop,
}
impl NativeIssueContext {
    pub(super) fn new(source: Arc<BrokerSource>, session: Uuid, broker_stop: BrokerStop) -> Self {
        Self {
            source,
            session,
            broker_stop,
        }
    }
}
pub struct NativeIssueAllocation {
    original: Uuid,
    copy: Uuid,
    selection: IssueTaskSelection,
    stop: VolumeCancellation,
    attempted: bool,
}
impl NativeIssueAllocation {
    pub fn new(selection: IssueTaskSelection) -> Result<Self> {
        selection.validate()?;
        Ok(Self {
            original: Uuid::new_v4(),
            copy: Uuid::new_v4(),
            selection,
            stop: VolumeCancellation::default(),
            attempted: false,
        })
    }
    pub fn original(&self) -> Uuid {
        self.original
    }
    pub fn project(&self) -> Uuid {
        self.selection.project
    }
    pub fn stop(&self) -> VolumeCancellation {
        self.stop.clone()
    }
    pub fn prepare<'a>(
        &'a mut self,
        service: &'a Arc<CoordinatorService>,
        core: &'a Arc<CoreSession>,
        context: NativeIssueContext,
    ) -> Result<IssueTaskSubmission<'a>> {
        if self.attempted {
            return Err(unavailable());
        }
        self.attempted = true;
        if self.stop.is_cancelled()
            || context.broker_stop.stopped()
            || !Arc::ptr_eq(service, &context.source.service)
            || !Arc::ptr_eq(core, &context.source.core)
            || context.source.project() != self.selection.project
        {
            return Err(unavailable());
        }
        let gate = service.store.dispatch_guard().map_err(persistence)?;
        let mut guards = context.source.current(&gate)?;
        let catalog = service.project_catalog(core)?;
        if catalog.selected_project_id != Some(self.selection.project)
            || catalog.project_revision != self.selection.project_revision
        {
            return Err(unavailable());
        }
        let evidence = require_issue(service, &gate, &context, self.selection.issue_action)?;
        let number = evidence
            .binding
            .arguments
            .get("issue_number")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(unavailable)?;
        let lifecycle = active_project_fence(&service.store, self.selection.project)?;
        let launches = GitLaunchObservation::begin();
        let source =
            service.resolve_working_copy_process_free(core, self.selection.project, "original")?;
        let repository = NativeGitRead.open(&source.root).map_err(persistence)?;
        let baseline = NativeGitRead
            .capture_clean_agent_baseline(&repository)
            .map_err(persistence)?;
        if launches.finish().is_none()
            || service.verify_working_copy_process_free(core, &source.binding)? != source.root
        {
            return Err(unavailable());
        }
        guards.push(ProjectionGuard {
            key: broker_journal::key(self.selection.project, self.selection.issue_action),
            expected_revision: evidence.stage,
        });
        guards.sort_by(|a, b| a.key.cmp(&b.key));
        let record = Record {
            format: 1,
            selection: self.selection.clone(),
            session: context.session,
            issue_digest: broker_journal::digest(&evidence)?,
            source: source.binding,
            lifecycle_generation: lifecycle.generation,
            guards,
            view: IssueTaskView {
                original: self.original,
                project: self.selection.project,
                revision: 1,
                phase: IssueTaskPhase::CopyIntent,
                issue_action: self.selection.issue_action,
                issue_number: number,
                owner: context.source.account().configuration.owner().into(),
                repository: context.source.account().configuration.repository().into(),
                provider: self.selection.provider,
                title: self.selection.title.clone(),
                instructions: self.selection.instructions.clone(),
                copy_id: format!("agent:{}", self.copy),
                baseline: baseline.snapshot().id().into(),
                source_commit: baseline
                    .snapshot()
                    .source_head()
                    .ok_or_else(unavailable)?
                    .into(),
                prepared_copy: None,
                baseline_commit: None,
            },
        };
        value(&record)?;
        Ok(IssueTaskSubmission {
            service,
            core,
            allocation: self,
            gate,
            context: Some(context),
            record,
            baseline: Some(baseline),
            lifecycle,
            committed: false,
        })
    }
}
pub struct IssueTaskSubmission<'a> {
    service: &'a Arc<CoordinatorService>,
    core: &'a Arc<CoreSession>,
    allocation: &'a NativeIssueAllocation,
    gate: DispatchGuard<'a>,
    context: Option<NativeIssueContext>,
    record: Record,
    baseline: Option<AgentBaseline>,
    lifecycle: ActiveProjectFence,
    committed: bool,
}
impl IssueTaskSubmission<'_> {
    /// One local intent write, under the exact guard exposed by this fixed type.
    /// The desktop caller must hold its exact resources before this invocation.
    pub fn commit(&mut self) -> Result<NativeIssueTask> {
        if self.committed {
            return Err(unavailable());
        }
        self.committed = true;
        let context = self.context.take().ok_or_else(unavailable)?;
        let baseline = self.baseline.take().ok_or_else(unavailable)?;
        require_current(
            self.service,
            self.core,
            &self.gate,
            &context,
            &self.record,
            &self.allocation.stop,
        )?;
        baseline.verify_source().map_err(persistence)?;
        let result = self
            .service
            .store
            .commit_with_inventory_with_dispatch(
                &self.gate,
                &key(self.record.view.project, self.record.view.original),
                0,
                &command(self.record.view.original, 1),
                &value(&self.record)?,
                &[],
                &[],
                &self.record.guards,
                &publication::inventory(self.record.view.project),
            )
            .map_err(persistence)?;
        if result.duplicate {
            return Err(unavailable());
        }
        let source = Arc::new(IssueCopyFence {
            context,
            original: self.record.clone(),
            stop: self.allocation.stop.clone(),
            lifecycle: self.lifecycle.clone(),
        });
        Ok(NativeIssueTask {
            source,
            baseline: Arc::new(baseline),
            copy: self.allocation.copy,
            copy_attempted: false,
            view: self.record.view.clone(),
        })
    }
}
/// The original source remains retained by both this task and its physical
/// materializer. Every copy mutation rechecks it under the actual Store guard.
pub(crate) struct IssueCopyFence {
    context: NativeIssueContext,
    original: Record,
    stop: VolumeCancellation,
    lifecycle: ActiveProjectFence,
}
impl IssueCopyFence {
    pub(crate) fn require(&self, gate: &DispatchGuard<'_>) -> Result<()> {
        let source = &self.context.source;
        require_current(
            &source.service,
            &source.core,
            gate,
            &self.context,
            &self.original,
            &self.stop,
        )?;
        let observed = read_record(
            &source.service,
            gate,
            self.original.view.project,
            self.original.view.original,
            1,
        )?;
        if value(&observed)? != value(&self.original)? {
            return Err(unavailable());
        }
        Ok(())
    }
    pub(crate) fn copy_id(&self) -> &str {
        &self.original.view.copy_id
    }
    pub(crate) fn binding(&self) -> &WorkingCopyBinding {
        &self.original.source
    }
    pub(crate) fn lifecycle(&self) -> &ActiveProjectFence {
        &self.lifecycle
    }
    pub(crate) fn options(&self) -> VolumeOperationOptions {
        VolumeOperationOptions {
            cancellation: self.stop.clone(),
            ..VolumeOperationOptions::default()
        }
    }
}
pub struct NativeIssueTask {
    source: Arc<IssueCopyFence>,
    baseline: Arc<AgentBaseline>,
    copy: Uuid,
    copy_attempted: bool,
    view: IssueTaskView,
}
impl NativeIssueTask {
    pub fn view(&self) -> IssueTaskView {
        self.view.clone()
    }
    pub fn materialize(&mut self, app_parent: &Path) -> Result<IssueTaskView> {
        if self.copy_attempted {
            return Err(unavailable());
        }
        self.copy_attempted = true;
        let source = &self.source.context.source;
        let (copy, baseline_commit) = source.service.materialize_issue_agent_copy(
            &source.core,
            self.copy,
            Arc::clone(&self.baseline),
            app_parent,
            Arc::clone(&self.source),
        )?;
        self.publish_copy(copy, baseline_commit)
    }
    fn publish_copy(
        &mut self,
        copy: ResolvedWorkingCopy,
        baseline_commit: String,
    ) -> Result<IssueTaskView> {
        let source = &self.source.context.source;
        let gate = source.service.store.dispatch_guard().map_err(persistence)?;
        self.source.require(&gate)?;
        if copy.binding.project_id != self.view.project
            || copy.binding.working_copy_id != self.view.copy_id
            || source
                .service
                .verify_working_copy_process_free(&source.core, &copy.binding)?
                != copy.root
        {
            return Err(unavailable());
        }
        let mut record = self.source.original.clone();
        record.view.revision = 2;
        record.view.phase = IssueTaskPhase::Prepared;
        record.view.prepared_copy = Some(copy.binding);
        record.view.baseline_commit = Some(baseline_commit);
        let result = source
            .service
            .store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(self.view.project, self.view.original),
                1,
                &command(self.view.original, 2),
                &value(&record)?,
                &[],
                &[],
                &record.guards,
                &publication::inventory(self.view.project),
            )
            .map_err(persistence)?;
        if result.duplicate {
            return Err(unavailable());
        }
        self.view = record.view;
        Ok(self.view())
    }
}
fn require_issue(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    context: &NativeIssueContext,
    action: Uuid,
) -> Result<broker_journal::Record> {
    let evidence = broker_journal::read(service, gate, context.source.project(), action)?;
    if evidence.binding.session != context.session
        || evidence.binding.setup != context.source.setup_original()
        || evidence.binding.approval != context.source.approval_original()
        || &evidence.binding.account != context.source.account()
        || evidence.binding.consent_digest != context.source.consent_digest()?
        || evidence.phase != ActionPhase::Completed
        || evidence.binding.tool != "issue_read"
        || evidence
            .binding
            .arguments
            .get("method")
            .and_then(serde_json::Value::as_str)
            != Some("get")
        || evidence.result.as_ref().is_none_or(|v| {
            !v.is_object()
                || v.get("isError")
                    .is_some_and(|v| v != &serde_json::Value::Bool(false))
        })
    {
        return Err(unavailable());
    }
    let number = evidence
        .binding
        .arguments
        .get("issue_number")
        .and_then(serde_json::Value::as_u64)
        .filter(|n| (1..=i32::MAX as u64).contains(n))
        .ok_or_else(unavailable)?;
    if evidence.binding.arguments
        != context.source.tool_arguments(
            "issue_read",
            &serde_json::json!({"method":"get", "issue_number":number}),
        )?
    {
        return Err(unavailable());
    }
    Ok(evidence)
}
fn require_current(
    service: &CoordinatorService,
    core: &CoreSession,
    gate: &DispatchGuard<'_>,
    context: &NativeIssueContext,
    record: &Record,
    stop: &VolumeCancellation,
) -> Result<()> {
    if stop.is_cancelled() || context.broker_stop.stopped() {
        return Err(unavailable());
    }
    journal::current_core(service, gate, core)?;
    let mut guards = context.source.current(gate)?;
    let evidence = require_issue(service, gate, context, record.view.issue_action)?;
    guards.push(ProjectionGuard {
        key: broker_journal::key(record.view.project, record.view.issue_action),
        expected_revision: evidence.stage,
    });
    guards.sort_by(|a, b| a.key.cmp(&b.key));
    let catalog = service.project_catalog(core)?;
    let lifecycle = active_project_fence(&service.store, record.view.project)?;
    if guards != record.guards
        || broker_journal::digest(&evidence)? != record.issue_digest
        || catalog.selected_project_id != Some(record.view.project)
        || catalog.project_revision != record.selection.project_revision
        || lifecycle.generation != record.lifecycle_generation
    {
        return Err(unavailable());
    }
    service.verify_working_copy_process_free(core, &record.source)?;
    if stop.is_cancelled() || context.broker_stop.stopped() {
        return Err(unavailable());
    }
    Ok(())
}
fn key(project: Uuid, original: Uuid) -> String {
    format!("project.github.issue-task.v1.{project}.{original}")
}
fn command(original: Uuid, revision: u64) -> String {
    format!("github-issue-task:v1:{original}:record:{revision}")
}
fn value(record: &Record) -> Result<serde_json::Value> {
    record.selection.validate()?;
    let bytes = serde_json::to_vec(record).map_err(persistence)?;
    if bytes.len() > 32 * 1024 {
        return Err(unavailable());
    }
    serde_json::from_slice(&bytes).map_err(persistence)
}
fn read_record(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    original: Uuid,
    revision: u64,
) -> Result<Record> {
    if project.is_nil() || original.is_nil() || !(1..=2).contains(&revision) {
        return Err(unavailable());
    }
    let proof = service
        .store
        .authenticated_command_projection(&key(project, original), &command(original, revision))
        .map_err(persistence)?
        .ok_or_else(unavailable)?;
    let record: Record = serde_json::from_value(proof.projection.clone()).map_err(persistence)?;
    if record.format != 1
        || record.view.original != original
        || record.view.project != project
        || record.selection.project != project
        || record.view.revision != revision
        || proof.result.revision != revision
        || record.source.project_id != project
        || record.guards.is_empty()
        || record.guards.len() > 24
        || record.guards.windows(2).any(|p| p[0].key >= p[1].key)
        || proof.ownership != publication::inventory(project).primary.ownership
    {
        return Err(unavailable());
    }
    service
        .store
        .observe_inventoried_commit_with_dispatch(
            gate,
            &key(project, original),
            revision - 1,
            &command(original, revision),
            &value(&record)?,
            &[],
            &record.guards,
            &publication::inventory(project),
        )
        .map_err(persistence)?;
    let evidence = broker_journal::read(service, gate, project, record.view.issue_action)?;
    if broker_journal::digest(&evidence)? != record.issue_digest {
        return Err(unavailable());
    }
    if revision == 2 {
        let first = read_record(service, gate, project, original, 1)?;
        let mut normalized = record.clone();
        normalized.view.revision = 1;
        normalized.view.phase = IssueTaskPhase::CopyIntent;
        normalized.view.prepared_copy = None;
        normalized.view.baseline_commit = None;
        if value(&normalized)? != value(&first)?
            || record.view.phase != IssueTaskPhase::Prepared
            || record
                .view
                .prepared_copy
                .as_ref()
                .is_none_or(|c| c.project_id != project || c.working_copy_id != first.view.copy_id)
            || record
                .view
                .baseline_commit
                .as_ref()
                .is_none_or(|v| v.len() != 40)
        {
            return Err(unavailable());
        }
    } else if record.view.phase != IssueTaskPhase::CopyIntent
        || record.view.prepared_copy.is_some()
        || record.view.baseline_commit.is_some()
    {
        return Err(unavailable());
    }
    Ok(record)
}
impl CoordinatorService {
    pub fn publish_github_issue_task_record<T>(
        &self,
        core: &CoreSession,
        project: Uuid,
        original: Uuid,
        revision: u64,
        publish: impl FnOnce(IssueTaskView) -> T,
    ) -> Result<T> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        journal::current_core(self, &gate, core)?;
        let catalog = self.project_catalog(core)?;
        if !catalog.projects.iter().any(|p| p.id == project.to_string()) {
            return Err(unavailable());
        }
        let lifecycle = active_project_fence(&self.store, project)?;
        let record = read_record(self, &gate, project, original, revision)?;
        if lifecycle.generation != record.lifecycle_generation {
            return Err(unavailable());
        }
        Ok(publish(record.view))
    }
}

/// Bounded historical metadata. A missing catalogue row is an omission, never
/// proof that a task or physical copy did not exist.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueTaskPage {
    pub tasks: Vec<IssueTaskView>,
    pub after: Option<String>,
    pub upper_bound: Option<String>,
    pub has_more: bool,
}
pub(super) fn validate_page(
    project: Uuid,
    after: Option<&str>,
    upper: Option<&str>,
    limit: usize,
) -> Result<()> {
    let prefix = format!("project.github.issue-task.v1.{project}.");
    if project.is_nil()
        || !(1..=8).contains(&limit)
        || after.into_iter().chain(upper).any(|key| {
            key.len() != prefix.len() + 36
                || key
                    .strip_prefix(&prefix)
                    .and_then(|id| Uuid::parse_str(id).ok())
                    .is_none_or(|id| id.is_nil())
        })
        || after.zip(upper).is_some_and(|(a, b)| a > b)
    {
        return Err(unavailable());
    }
    Ok(())
}
pub(super) fn read_page(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    after: Option<&str>,
    upper: Option<&str>,
    limit: usize,
) -> Result<IssueTaskPage> {
    validate_page(project, after, upper, limit)?;
    let prefix = format!("project.github.issue-task.v1.{project}.");
    let selected = service
        .store
        .command_projection_keys_page(&prefix, after, upper, limit)
        .map_err(persistence)?;
    let lifecycle = active_project_fence(&service.store, project)?;
    let mut tasks = Vec::with_capacity(selected.keys.len());
    for key in &selected.keys {
        let original = key
            .strip_prefix(&prefix)
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(unavailable)?;
        let head = service
            .store
            .authenticated_latest_projection(key)
            .map_err(persistence)?
            .ok_or_else(unavailable)?;
        let record: Record =
            serde_json::from_value(head.projection.clone()).map_err(persistence)?;
        let exact = read_record(service, gate, project, original, record.view.revision)?;
        if head.command_id != command(original, exact.view.revision)
            || head.result.revision != exact.view.revision
            || head.projection != value(&exact)?
            || exact.lifecycle_generation != lifecycle.generation
        {
            return Err(unavailable());
        }
        tasks.push(exact.view);
    }
    Ok(IssueTaskPage {
        tasks,
        after: selected.keys.last().cloned(),
        upper_bound: selected.upper_bound,
        has_more: selected.has_more,
    })
}
