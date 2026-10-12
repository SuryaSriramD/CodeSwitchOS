//! Fixed authenticated read-only broker evidence. It cannot recreate a native
//! action, SDK session, credential owner, grant or submission permit.
use super::{
    broker::{ActionStatus, BrokerFailure, HistoryPage},
    broker_journal, journal, persistence, unavailable, Result,
};
use crate::{execution::CoreSession, service::CoordinatorService};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
#[derive(Clone, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum HistoryRequest {
    Page {
        project: Uuid,
        after: Option<String>,
        upper_bound: Option<String>,
        limit: usize,
    },
    IssueTasks {
        project: Uuid,
        after: Option<String>,
        upper_bound: Option<String>,
        limit: usize,
    },
    IssueTask {
        project: Uuid,
        original: Uuid,
        revision: u64,
    },
    Action {
        project: Uuid,
        original: Uuid,
    },
    Publication {
        project: Uuid,
        original: Uuid,
    },
    PublicationWorkflow {
        project: Uuid,
        original: Uuid,
        revision: u64,
    },
    PublicationChecks {
        project: Uuid,
        original: Uuid,
        check: crate::integration_check_evidence::NativeCheckEvidenceRef,
    },
}
impl HistoryRequest {
    pub fn project(&self) -> Uuid {
        match self {
            Self::Page { project, .. }
            | Self::IssueTasks { project, .. }
            | Self::IssueTask { project, .. }
            | Self::Action { project, .. }
            | Self::Publication { project, .. }
            | Self::PublicationWorkflow { project, .. }
            | Self::PublicationChecks { project, .. } => *project,
        }
    }
    pub fn validate(&self) -> Result<()> {
        if self.project().is_nil() {
            return Err(unavailable());
        }
        match self {
            Self::IssueTasks {
                project,
                after,
                upper_bound,
                limit,
            } => {
                super::issue_task::validate_page(
                    *project,
                    after.as_deref(),
                    upper_bound.as_deref(),
                    *limit,
                )?;
            }
            Self::IssueTask { revision, .. } if !(1..=2).contains(revision) => {
                return Err(unavailable())
            }
            Self::Page {
                project,
                after,
                upper_bound,
                limit,
            } => {
                let prefix = format!("project.external.action.v1.{project}.");
                if !(1..=128).contains(limit)
                    || after.iter().chain(upper_bound).any(|key| {
                        key.len() != prefix.len() + 36
                            || key
                                .strip_prefix(&prefix)
                                .and_then(|id| Uuid::parse_str(id).ok())
                                .is_none_or(|id| id.is_nil())
                    })
                {
                    return Err(unavailable());
                }
            }
            Self::IssueTask { original, .. }
            | Self::Action { original, .. }
            | Self::Publication { original, .. }
            | Self::PublicationWorkflow { original, .. }
            | Self::PublicationChecks { original, .. }
                if original.is_nil() =>
            {
                return Err(unavailable())
            }
            Self::PublicationWorkflow { revision, .. } if *revision < 2 => {
                return Err(unavailable())
            }
            Self::PublicationChecks { project, check, .. }
                if *project != check.project_id || check.batch_id.is_nil() =>
            {
                return Err(unavailable())
            }
            _ => {}
        }
        Ok(())
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionEvidence {
    pub project: Uuid,
    pub session: Uuid,
    pub setup_original: Uuid,
    pub approval_original: Uuid,
    pub status: ActionStatus,
    pub tool: String,
    pub arguments: Value,
    pub catalog_digest: String,
    pub consent_digest: String,
    pub wire_digest: Option<String>,
    pub sdk_request_id: Option<Value>,
    pub result: Option<Value>,
}
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HistoryValue {
    IssueTask {
        task: Box<super::issue_task::IssueTaskView>,
    },
    IssueTasks {
        project: Uuid,
        page: super::issue_task::IssueTaskPage,
    },
    Page {
        project: Uuid,
        page: HistoryPage,
    },
    Action {
        evidence: Box<ActionEvidence>,
    },
    Publication {
        preview: Box<super::publication::PublicationPreview>,
    },
    PublicationWorkflow {
        outcome: Box<super::publication_workflow::PublicationWorkflowView>,
    },
    PublicationChecks {
        evidence: Box<super::publication_checks::PublicationCheckEvidence>,
    },
}
impl CoordinatorService {
    pub fn publish_external_history_with_blobs<T>(
        &self,
        core: &CoreSession,
        request: &HistoryRequest,
        blobs: &codeswitch_storage::BlobStore,
        stop: &codeswitch_workspace::VolumeCancellation,
        publish: impl FnOnce(HistoryValue) -> T,
    ) -> Result<T> {
        request.validate()?;
        if let HistoryRequest::PublicationChecks {
            project,
            original,
            check,
        } = request
        {
            super::publication_checks::publish(
                self,
                core,
                blobs,
                stop,
                super::publication_checks::Selection {
                    project: *project,
                    original: *original,
                    check,
                },
                |evidence| {
                    publish(HistoryValue::PublicationChecks {
                        evidence: Box::new(evidence),
                    })
                },
            )
        } else {
            self.publish_external_history(core, request, publish)
        }
    }
    /// The callback may only commit the original bounded response slot. It must
    /// not wait, execute native effects, reenter Store, or invoke/drop a waker.
    /// The actual Store guard remains held through that one publication.
    pub fn publish_external_history<T>(
        &self,
        core: &CoreSession,
        request: &HistoryRequest,
        publish: impl FnOnce(HistoryValue) -> T,
    ) -> Result<T> {
        request.validate()?;
        if let HistoryRequest::IssueTask {
            project,
            original,
            revision,
        } = request
        {
            return self.publish_github_issue_task_record(
                core,
                *project,
                *original,
                *revision,
                |task| {
                    publish(HistoryValue::IssueTask {
                        task: Box::new(task),
                    })
                },
            );
        }
        if let HistoryRequest::PublicationWorkflow {
            project,
            original,
            revision,
        } = request
        {
            return self.publish_github_publication_record(
                core,
                *project,
                *original,
                *revision,
                |outcome| {
                    publish(HistoryValue::PublicationWorkflow {
                        outcome: Box::new(outcome),
                    })
                },
            );
        }
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        journal::current_core(self, &gate, core)?;
        let project = request.project();
        let catalog = self.project_catalog(core)?;
        if !catalog.projects.iter().any(|p| p.id == project.to_string()) {
            return Err(unavailable());
        }
        crate::project_lifecycle::active_project_fence(&self.store, project)?;
        let status = |record: &broker_journal::Record| ActionStatus {
            original: record.original,
            phase: record.phase,
            stopped: record.failure == Some(BrokerFailure::Stopped),
            failure: record.failure,
        };
        let value = match request {
            HistoryRequest::IssueTasks {
                after,
                upper_bound,
                limit,
                ..
            } => HistoryValue::IssueTasks {
                project,
                page: super::issue_task::read_page(
                    self,
                    &gate,
                    project,
                    after.as_deref(),
                    upper_bound.as_deref(),
                    *limit,
                )?,
            },
            HistoryRequest::IssueTask { .. }
            | HistoryRequest::PublicationChecks { .. }
            | HistoryRequest::PublicationWorkflow { .. } => return Err(unavailable()),
            HistoryRequest::Page {
                after,
                upper_bound,
                limit,
                ..
            } => {
                let prefix = format!("project.external.action.v1.{project}.");
                let page = self
                    .store
                    .command_projection_keys_page(
                        &prefix,
                        after.as_deref(),
                        upper_bound.as_deref(),
                        *limit,
                    )
                    .map_err(persistence)?;
                let mut actions = Vec::with_capacity(page.keys.len());
                for key in &page.keys {
                    let original = key
                        .strip_prefix(&prefix)
                        .and_then(|s| Uuid::parse_str(s).ok())
                        .ok_or_else(unavailable)?;
                    actions.push(status(&broker_journal::read(
                        self, &gate, project, original,
                    )?));
                }
                HistoryValue::Page {
                    project,
                    page: HistoryPage {
                        actions,
                        after: page.keys.last().cloned(),
                        upper_bound: page.upper_bound,
                        has_more: page.has_more,
                    },
                }
            }
            HistoryRequest::Publication { original, .. } => HistoryValue::Publication {
                preview: Box::new(super::publication::read(self, &gate, project, *original)?),
            },
            HistoryRequest::Action { original, .. } => {
                let record = broker_journal::read(self, &gate, project, *original)?;
                let action_status = status(&record);
                HistoryValue::Action {
                    evidence: Box::new(ActionEvidence {
                        project,
                        session: record.binding.session,
                        setup_original: record.binding.setup,
                        approval_original: record.binding.approval,
                        status: action_status,
                        tool: record.binding.tool,
                        arguments: record.binding.arguments,
                        catalog_digest: record.binding.catalog_digest,
                        consent_digest: record.binding.consent_digest,
                        wire_digest: record.wire_digest,
                        sdk_request_id: record.request_id,
                        result: record.result,
                    }),
                }
            }
        };
        // Only the immutable safe evidence selection reaches IPC. Account vault
        // references, HTTP headers, credentials and activation are never exposed.
        Ok(publish(value))
    }
}
