//! Local publication review records. Neither a saved preview nor a recovered
//! record authorizes commit, push, a pull request, or a credential operation.
use super::{broker::ActionPhase, broker_journal, journal, persistence, unavailable, Result};
use crate::{
    execution::CoreSession,
    project_lifecycle::active_project_fence,
    service::{self, CoordinatorService},
    working_copy::WorkingCopyBinding,
};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, ProjectionGuard,
};
use codeswitch_workspace::source_control::{
    GitLaunchObservation, NativeGitRead, NativePublicationCapture, PublicationGitDataManifest,
    PublicationSnapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use uuid::Uuid;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationSelection {
    pub project: Uuid,
    pub project_revision: u64,
    pub issue_action: Uuid,
    pub working_copy_id: String,
    pub base_commit: String,
    pub base_branch: String,
    pub title: String,
    pub body: String,
}
impl PublicationSelection {
    pub fn validate(&self) -> Result<()> {
        if self.project.is_nil()
            || self.issue_action.is_nil()
            || self.project_revision == 0
            || self.working_copy_id.is_empty()
            || self.working_copy_id.len() > 256
            || !oid(&self.base_commit)
            || !branch(&self.base_branch)
            || self.title.trim().is_empty()
            || self.title.len() > 160
            || self.title.chars().any(char::is_control)
            || self.body.len() > 16 * 1024
            || self
                .body
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err(unavailable());
        }
        Ok(())
    }
}
fn oid(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn branch(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && !value.contains("..")
        && value.split('/').all(|p| {
            !p.is_empty() && !p.starts_with('.') && !p.ends_with('.') && !p.ends_with(".lock")
        })
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationPreview {
    pub original: Uuid,
    pub project: Uuid,
    pub issue_action: Uuid,
    pub issue_number: u64,
    pub issue_evidence_digest: String,
    pub owner: String,
    pub repository: String,
    pub working_copy: WorkingCopyBinding,
    pub snapshot: PublicationSnapshot,
    pub base_branch: String,
    pub head_branch: String,
    pub title: String,
    pub body: String,
    pub content_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_data: Option<PublicationGitDataManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_plan: Option<super::publication_rest::PublicationRestManifest>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    format: u32,
    revision: u64,
    lifecycle_generation: u64,
    guards: Vec<ProjectionGuard>,
    preview: PublicationPreview,
}
/// Native allocation is retained before capture. There is no deserialize or
/// caller-selected original identity constructor, and capture is one attempt.
pub struct NativePublicationAllocation {
    original: Uuid,
    selection: PublicationSelection,
    stopped: Arc<AtomicBool>,
    attempted: bool,
}
impl NativePublicationAllocation {
    pub fn new(selection: PublicationSelection) -> Result<Self> {
        selection.validate()?;
        Ok(Self {
            original: Uuid::new_v4(),
            selection,
            stopped: Arc::new(AtomicBool::new(false)),
            attempted: false,
        })
    }
    pub fn original(&self) -> Uuid {
        self.original
    }
    pub fn project(&self) -> Uuid {
        self.selection.project
    }
    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stopped)
    }
    pub fn prepare<'a>(
        &'a mut self,
        service: &'a CoordinatorService,
        core: &'a CoreSession,
    ) -> Result<PublicationSubmission<'a>> {
        if self.attempted {
            return Err(unavailable());
        }
        self.attempted = true;
        if self.stopped.load(Ordering::Acquire) {
            return Err(unavailable());
        }
        let gate = service.store.dispatch_guard().map_err(persistence)?;
        let core_guard = journal::current_core(service, &gate, core)?;
        let request = &self.selection;
        let catalog = service.project_catalog(core)?;
        if catalog.selected_project_id != Some(request.project)
            || catalog.project_revision != request.project_revision
        {
            return Err(unavailable());
        }
        let lifecycle = active_project_fence(&service.store, request.project)?;
        let evidence = broker_journal::read(service, &gate, request.project, request.issue_action)?;
        if evidence.phase != ActionPhase::Completed
            || evidence.binding.tool != "issue_read"
            || evidence
                .binding
                .arguments
                .get("method")
                .and_then(Value::as_str)
                != Some("get")
            || evidence.result.as_ref().is_none_or(|result| {
                !result.is_object()
                    || result
                        .get("isError")
                        .is_some_and(|v| v != &Value::Bool(false))
            })
        {
            return Err(unavailable());
        }
        let issue_number = evidence
            .binding
            .arguments
            .get("issue_number")
            .and_then(Value::as_u64)
            .filter(|n| (1..=i32::MAX as u64).contains(n))
            .ok_or_else(unavailable)?;
        let configuration = &evidence.binding.account.configuration;
        let expected = configuration.read_arguments(
            "issue_read",
            &serde_json::json!({"method":"get","issue_number":issue_number}),
        )?;
        if expected != evidence.binding.arguments {
            return Err(unavailable());
        }
        let launches = GitLaunchObservation::begin();
        let selected = service.resolve_working_copy_process_free(
            core,
            request.project,
            &request.working_copy_id,
        )?;
        let repository = NativeGitRead.open(&selected.root).map_err(persistence)?;
        let capture = NativeGitRead
            .capture_publication(&repository, &request.base_commit)
            .map_err(persistence)?;
        let git_data = capture.materialize_git_data().map_err(persistence)?;
        if service.verify_working_copy_process_free(core, &selected.binding)? != selected.root
            || launches.finish().is_none()
        {
            return Err(unavailable());
        }
        let mut guards = vec![
            core_guard,
            lifecycle.projection_guard,
            ProjectionGuard {
                key: service::PROJECTION_KEY.into(),
                expected_revision: catalog.project_revision,
            },
            ProjectionGuard {
                key: service::projects::KEY.into(),
                expected_revision: catalog.revision,
            },
            ProjectionGuard {
                key: broker_journal::key(request.project, request.issue_action),
                expected_revision: evidence.stage,
            },
        ];
        guards.sort_by(|a, b| a.key.cmp(&b.key));
        let mut preview = PublicationPreview {
            original: self.original,
            project: request.project,
            issue_action: request.issue_action,
            issue_number,
            issue_evidence_digest: broker_journal::digest(&evidence)?,
            owner: configuration.owner().into(),
            repository: configuration.repository().into(),
            working_copy: selected.binding,
            snapshot: capture.snapshot().clone(),
            base_branch: request.base_branch.clone(),
            head_branch: format!("codeswitch/{}", self.original),
            title: request.title.clone(),
            body: request.body.clone(),
            content_digest: String::new(),
            git_data: Some(git_data.manifest().clone()),
            rest_plan: None,
        };
        preview.rest_plan = Some(
            super::publication_rest::freeze(&git_data, &preview)?
                .manifest()
                .clone(),
        );
        preview.content_digest = content_digest(&preview)?;
        let record = Record {
            format: 1,
            revision: 1,
            lifecycle_generation: lifecycle.generation,
            guards,
            preview,
        };
        value(&record)?;
        Ok(PublicationSubmission {
            service,
            core,
            gate,
            original: self,
            capture,
            record,
            committed: false,
        })
    }
}
/// The actual Store gate and exact native capture remain held through the one
/// fixed local record write. This type cannot perform a remote operation.
pub struct PublicationSubmission<'a> {
    service: &'a CoordinatorService,
    core: &'a CoreSession,
    gate: DispatchGuard<'a>,
    original: &'a NativePublicationAllocation,
    capture: NativePublicationCapture,
    record: Record,
    committed: bool,
}
impl PublicationSubmission<'_> {
    pub fn commit(&mut self) -> Result<PublicationPreview> {
        if self.committed {
            return Err(unavailable());
        }
        self.committed = true;
        if self.original.stopped.load(Ordering::Acquire) {
            return Err(unavailable());
        }
        journal::current_core(self.service, &self.gate, self.core)?;
        let lifecycle = active_project_fence(&self.service.store, self.record.preview.project)?;
        if lifecycle.generation != self.record.lifecycle_generation {
            return Err(unavailable());
        }
        let launches = GitLaunchObservation::begin();
        self.capture.revalidate().map_err(persistence)?;
        self.service
            .verify_working_copy_process_free(self.core, &self.record.preview.working_copy)?;
        if launches.finish().is_none() || self.original.stopped.load(Ordering::Acquire) {
            return Err(unavailable());
        }
        let result = self
            .service
            .store
            .commit_with_inventory_with_dispatch(
                &self.gate,
                &key(self.record.preview.project, self.record.preview.original),
                0,
                &command(self.record.preview.original, 1),
                &value(&self.record)?,
                &[],
                &[],
                &self.record.guards,
                &inventory(self.record.preview.project),
            )
            .map_err(persistence)?;
        if result.duplicate {
            return Err(unavailable());
        }
        Ok(self.record.preview.clone())
    }
}
pub(super) fn key(project: Uuid, original: Uuid) -> String {
    format!("project.github.publication.v1.{project}.{original}")
}
pub(super) fn command(original: Uuid, revision: u64) -> String {
    format!("github-publication:v1:{original}:record:{revision}")
}
pub(super) fn inventory(project: Uuid) -> CommitInventory {
    let attribution = InventoryAttribution {
        ownership: InventoryOwnership::project(project.to_string()),
        resources: vec![],
    };
    CommitInventory {
        primary: attribution.clone(),
        command: attribution,
        companions: Default::default(),
        events: vec![],
    }
}
fn value(record: &Record) -> Result<Value> {
    let bytes = serde_json::to_vec(record).map_err(persistence)?;
    if bytes.len() > 512 * 1024 {
        return Err(unavailable());
    }
    serde_json::from_slice(&bytes).map_err(persistence)
}
fn content_digest(preview: &PublicationPreview) -> Result<String> {
    let mut canonical = preview.clone();
    canonical.content_digest.clear();
    broker_journal::digest(&("CodeSwitchOS/github-publication-preview/v1", canonical))
}
/// History is evidence only. It never reconstructs allocation, a write profile,
/// a credential, an approval, a transport owner, or a fresh request permit.
pub(super) fn read(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    original: Uuid,
) -> Result<PublicationPreview> {
    let key = key(project, original);
    let proof = service
        .store
        .authenticated_command_projection(&key, &command(original, 1))
        .map_err(persistence)?
        .ok_or_else(unavailable)?;
    let record: Record = serde_json::from_value(proof.projection.clone()).map_err(persistence)?;
    if record.format != 1
        || record.revision != 1
        || record.preview.project != project
        || record.preview.original != original
        || record
            .guards
            .iter()
            .find(|guard| guard.key == crate::project_lifecycle::project_lifecycle_key(project))
            .is_none_or(|guard| {
                (guard.expected_revision == 0) != (record.lifecycle_generation == 0)
            })
        || record.guards.is_empty()
        || record.guards.len() > 16
        || record.guards.windows(2).any(|g| g[0].key >= g[1].key)
        || record.preview.content_digest != content_digest(&record.preview)?
        || proof.result.revision != 1
        || proof.ownership != inventory(project).primary.ownership
    {
        return Err(unavailable());
    }
    service
        .store
        .observe_inventoried_commit_with_dispatch(
            gate,
            &key,
            0,
            &command(original, 1),
            &value(&record)?,
            &[],
            &record.guards,
            &inventory(project),
        )
        .map_err(persistence)?;
    // Redaction/missing issue provenance invalidates future presentation of the
    // original issue context; it never creates a replacement request.
    let issue = broker_journal::read(service, gate, project, record.preview.issue_action)?;
    if broker_journal::digest(&issue)? != record.preview.issue_evidence_digest {
        return Err(unavailable());
    }
    Ok(record.preview)
}

#[cfg(test)]
#[path = "external_connections_publication_tests.rs"]
mod tests;

#[cfg(test)]
pub(crate) fn test_issue_source(
    service: &Arc<CoordinatorService>,
    core: &Arc<CoreSession>,
    project: Uuid,
) -> Uuid {
    broker_journal::test_completed_issue(service, core, project, false)
}

pub(super) fn require_current_lifecycle(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    original: Uuid,
    generation: u64,
) -> Result<()> {
    read(service, gate, project, original)?;
    let proof = service
        .store
        .authenticated_command_projection(&key(project, original), &command(original, 1))
        .map_err(persistence)?
        .ok_or_else(unavailable)?;
    let record: Record = serde_json::from_value(proof.projection).map_err(persistence)?;
    if record.lifecycle_generation != generation {
        return Err(unavailable());
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn test_workflow_fixture() -> (
    tempfile::TempDir,
    Arc<CoordinatorService>,
    Arc<CoreSession>,
    PublicationPreview,
    codeswitch_workspace::source_control::NativePublicationGitData,
) {
    tests::workflow_fixture()
}
