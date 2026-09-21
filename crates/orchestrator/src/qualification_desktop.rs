//! Read-only, bounded qualification history for an authenticated selected worker job.
//! Saved measurements are historical coverage, never a desktop execution permit.
use crate::{
    admission::AdmissionRole,
    execution::CoreSession,
    plans::{PlanRegistry, TeamPlanStatus},
    qualification::{
        required_gates, QualificationGate, QualificationIssue, QualificationProvenance,
        QualificationReadiness, QualificationSource,
    },
    service::CoordinatorService,
    workspace_lifecycle::WorkspaceLifecycleService,
    Error, Result,
};
use codeswitch_providers::ProviderKind;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const PREFIX: &str = "native.qualification.v1.";
const SCAN_LIMIT: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerQualificationRequest {
    pub job_id: Uuid,
    pub expected_job_revision: u64,
    pub after: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerQualificationBinding {
    pub job_id: Uuid,
    pub job_revision: u64,
    pub project_id: Uuid,
    pub team_id: Uuid,
    pub team_revision: u64,
    pub selection_revision: u64,
    pub workspace_id: Uuid,
    pub assignment_id: Uuid,
    pub assignment_generation: u64,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    pub provider: ProviderKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QualificationBindingIssue {
    WorkspaceUnavailable,
    WorkspaceChanged,
    ProviderChanged,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerQualificationItem {
    pub id: Uuid,
    pub revision: u64,
    pub job_id: Uuid,
    pub project_id: Uuid,
    pub profile_id: Uuid,
    pub provider: ProviderKind,
    pub account_binding_id: Uuid,
    pub account_generation: u64,
    pub policy_revision: u64,
    pub measured_at_ms: u64,
    pub expires_at_ms: u64,
    pub provenance: QualificationProvenance,
    pub observed_gates: Vec<QualificationGate>,
    pub missing_gates: Vec<QualificationGate>,
    pub issues: Vec<QualificationIssue>,
    pub binding_issues: Vec<QualificationBindingIssue>,
    pub revoked: bool,
    pub sources: Vec<QualificationSource>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerQualificationPage {
    pub request: WorkerQualificationRequest,
    pub binding: WorkerQualificationBinding,
    pub captured_at: String,
    pub required_gates: Vec<QualificationGate>,
    pub items: Vec<WorkerQualificationItem>,
    /// Number of global qualification keys examined, not matching job records.
    pub scanned_records: usize,
    pub next_cursor: Option<String>,
    pub read_only: bool,
    pub execution_available: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    version: u8,
    binding: WorkerQualificationBinding,
    core_instance: Uuid,
    core_generation: u64,
    after: String,
    upper: String,
}

impl CoordinatorService {
    /// Reads existing receipts plus cheap current file/scope metadata through inspect.
    /// Never hashes files, executes a process, reads credentials, or enrolls a profile.
    pub fn worker_qualification_history(
        &self,
        session: &CoreSession,
        request: &WorkerQualificationRequest,
    ) -> Result<WorkerQualificationPage> {
        if request.job_id.is_nil()
            || request.expected_job_revision == 0
            || !(1..=16).contains(&request.limit)
            || request
                .after
                .as_ref()
                .is_some_and(|value| value.len() > 4096)
        {
            return Err(unavailable());
        }
        // Filesystem metadata is observed outside the dispatch gate. Recheck
        // exact persisted dependencies at the end; this read grants no permit.
        let binding = self.qualification_job_binding(session, request)?;
        let account_revision = self.connections()?.revision;
        let admission_revision = crate::admission::AdmissionService::new(&self.store)
            .snapshot()?
            .revision;
        let workspace = WorkspaceLifecycleService::new(&self.store).snapshot()?;
        let mut observed_records = Vec::new();
        let cursor: Option<Cursor> = request
            .after
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| unavailable())?;
        if let Some(cursor) = &cursor {
            if cursor.version != 1
                || cursor.binding != binding
                || cursor.core_instance != session.instance()
                || cursor.core_generation != session.generation()
                || cursor.after > cursor.upper
            {
                return Err(unavailable());
            }
            // Bounds must still name authenticated qualification records; an
            // opaque cursor is only a read position, never an evidence source.
            for key in [&cursor.after, &cursor.upper] {
                let ready = self.qualification().inspect(session, record_id(key)?)?;
                observed_records.push((
                    key.clone(),
                    ready.record.revision,
                    serde_json::to_value(&ready.record).map_err(|_| unavailable())?,
                ));
            }
        }
        let page = self
            .store
            .projection_keys_page(
                PREFIX,
                cursor.as_ref().map(|c| c.after.as_str()),
                cursor.as_ref().map(|c| c.upper.as_str()),
                SCAN_LIMIT,
            )
            .map_err(|_| unavailable())?;
        let allocation = workspace.allocations.get(&binding.workspace_id);
        let mut items = Vec::new();
        let mut scanned_records = 0;
        for key in &page.keys {
            let ready = self.qualification().inspect(session, record_id(key)?)?;
            observed_records.push((
                key.clone(),
                ready.record.revision,
                serde_json::to_value(&ready.record).map_err(|_| unavailable())?,
            ));
            scanned_records += 1;
            if ready.record.binding.job_id != binding.job_id
                || ready.record.binding.project_id != binding.project_id
                || ready.record.binding.role != AdmissionRole::Worker
            {
                continue;
            }
            let mut binding_issues = Vec::new();
            if ready.record.binding.connection.provider != binding.provider {
                binding_issues.push(QualificationBindingIssue::ProviderChanged);
            }
            match &allocation {
                Some(allocation)
                    if allocation.workspace_scope == ready.record.binding.working_directory
                        && allocation.binding.workspace_id == binding.workspace_id
                        && allocation.binding.project_id == binding.project_id.to_string()
                        && allocation.binding.assignment_id
                            == Some(binding.assignment_id.to_string())
                        && allocation.binding.kind
                            == crate::managed_workspace::WorkspaceKind::Worker => {}
                Some(_) => binding_issues.push(QualificationBindingIssue::WorkspaceChanged),
                None => binding_issues.push(QualificationBindingIssue::WorkspaceUnavailable),
            }
            items.push(item(ready, binding_issues));
            if items.len() == request.limit {
                break;
            }
        }
        let has_more = scanned_records < page.keys.len() || page.has_more;
        let next_cursor = if has_more {
            Some(
                serde_json::to_string(&Cursor {
                    version: 1,
                    binding: binding.clone(),
                    core_instance: session.instance(),
                    core_generation: session.generation(),
                    after: page
                        .keys
                        .get(scanned_records.saturating_sub(1))
                        .ok_or_else(unavailable)?
                        .clone(),
                    upper: page.upper_bound.ok_or_else(unavailable)?,
                })
                .map_err(|_| unavailable())?,
            )
        } else {
            None
        };
        for (key, revision, value) in observed_records {
            let current = self
                .store
                .load_projection(&key)
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)?;
            if current.revision != revision || current.value != value {
                return Err(unavailable());
            }
        }
        if self.connections()?.revision != account_revision
            || crate::admission::AdmissionService::new(&self.store)
                .snapshot()?
                .revision
                != admission_revision
            || WorkspaceLifecycleService::new(&self.store)
                .snapshot()?
                .revision
                != workspace.revision
            || self.qualification_job_binding(session, request)? != binding
        {
            return Err(unavailable());
        }
        Ok(WorkerQualificationPage {
            request: request.clone(),
            binding,
            captured_at: chrono::Utc::now().to_rfc3339(),
            required_gates: required_gates().into_iter().collect(),
            items,
            scanned_records,
            next_cursor,
            read_only: true,
            execution_available: false,
        })
    }

    pub(crate) fn qualification_job_binding(
        &self,
        session: &CoreSession,
        request: &WorkerQualificationRequest,
    ) -> Result<WorkerQualificationBinding> {
        let job = self.assignment_workspaces().get(session, request.job_id)?;
        let (selection, _) = self.selected_plan_bounded(&job.request.selection)?;
        let team = PlanRegistry::new(&self.store)
            .snapshot(job.team_id)?
            .ok_or_else(unavailable)?;
        let plan = team.approved.as_ref().ok_or_else(unavailable)?;
        let assignment = plan
            .assignments
            .iter()
            .find(|a| {
                a.id == job.request.assignment_id
                    && a.generation == job.request.assignment_generation
            })
            .ok_or_else(unavailable)?;
        if job.revision != request.expected_job_revision
            || job.project_id != selection.project_id
            || job.team_id != selection.team_id
            || team.project_id != job.project_id
            || team.conversation_id != selection.conversation_id
            || team.status != TeamPlanStatus::Approved
            || plan.revision != job.request.approved_plan_revision
            || plan.content_hash != job.request.approved_plan_hash
        {
            return Err(unavailable());
        }
        Ok(WorkerQualificationBinding {
            job_id: job.job_id,
            job_revision: job.revision,
            project_id: job.project_id,
            team_id: job.team_id,
            team_revision: team.revision,
            selection_revision: selection.revision,
            workspace_id: job.workspace_id,
            assignment_id: assignment.id,
            assignment_generation: assignment.generation,
            approved_plan_revision: plan.revision,
            approved_plan_hash: plan.content_hash.clone(),
            provider: assignment.provider,
        })
    }
}

fn item(
    ready: QualificationReadiness,
    binding_issues: Vec<QualificationBindingIssue>,
) -> WorkerQualificationItem {
    let record = ready.record;
    WorkerQualificationItem {
        id: record.id,
        revision: record.revision,
        job_id: record.binding.job_id,
        project_id: record.binding.project_id,
        profile_id: record.binding.profile_id,
        provider: record.binding.connection.provider,
        account_binding_id: record.binding.connection.id,
        account_generation: record.binding.connection.generation,
        policy_revision: record.binding.policy_revision,
        measured_at_ms: record.measured_at_ms,
        expires_at_ms: record.expires_at_ms,
        provenance: record.provenance,
        observed_gates: record.observed_gates.into_iter().collect(),
        missing_gates: ready.missing_gates,
        issues: ready.issues,
        binding_issues,
        revoked: record.revoked,
        sources: ready.sources,
    }
}
fn record_id(key: &str) -> Result<Uuid> {
    let id: Uuid = key
        .strip_prefix(PREFIX)
        .ok_or_else(unavailable)?
        .parse()
        .map_err(|_| unavailable())?;
    if id.is_nil() || key != format!("{PREFIX}{id}") {
        return Err(unavailable());
    }
    Ok(id)
}
fn unavailable() -> Error {
    Error::Permission(
        "Qualification history is unavailable for this current worker selection".into(),
    )
}

#[cfg(test)]
#[path = "qualification_desktop_tests.rs"]
mod tests;
