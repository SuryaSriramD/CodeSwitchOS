//! Trusted desktop broker for encrypted project baselines. No provider execution.
use crate::{
    capture_archive::{
        CaptureArchiveService, CapturePreparation, CaptureRequest, PublishedCapture,
    },
    execution::CoreSession,
    service::CoordinatorService,
    Error, Result,
};
use codeswitch_workspace::SnapshotLimits;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Only user intent and optimistic revisions cross IPC. The core resolves the
/// registered project root, chooses limits and supplies current core authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureProjectBaselineRequest {
    pub command_id: String,
    pub expected_project_id: Uuid,
    pub expected_selection_revision: u64,
    pub selected_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBaselineSummary {
    pub capture_id: Uuid,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub file_count: usize,
    pub raw_bytes: u64,
    pub source_head: Option<String>,
    pub selected_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBaselineView {
    pub project_id: Option<Uuid>,
    pub selection_revision: u64,
    pub selected: Option<ProjectBaselineSummary>,
}

impl CoordinatorService {
    /// Saved metadata only. Reading this view does not authenticate the archive
    /// again, reread source files, reselect a baseline or grant execution.
    pub fn project_baseline_view(&self) -> Result<ProjectBaselineView> {
        let project_id = self
            .snapshot()?
            .project
            .map(|project| Uuid::parse_str(&project.id))
            .transpose()
            .map_err(persistence)?;
        let service = CaptureArchiveService::new(&self.store);
        let selection = project_id
            .map(|project| service.selection(project))
            .transpose()?
            .flatten();
        let selected = if let Some(selection) = &selection {
            let capture = service
                .record(selection.capture_id)?
                .ok_or_else(|| persistence("Selected capture metadata is missing"))?;
            if Some(capture.project_id) != project_id
                || capture.snapshot_id != selection.snapshot_id
                || capture.capture_digest != selection.capture_digest
            {
                return Err(persistence("Selected project baseline is inconsistent"));
            }
            Some(ProjectBaselineSummary {
                capture_id: capture.capture_id,
                snapshot_id: capture.snapshot_id,
                capture_digest: capture.capture_digest,
                file_count: capture.file_count,
                raw_bytes: capture.raw_bytes,
                source_head: capture.source_head,
                selected_paths: capture.selected_paths,
            })
        } else {
            None
        };
        Ok(ProjectBaselineView {
            project_id,
            selection_revision: selection.map_or(0, |value| value.revision),
            selected,
        })
    }

    /// Fix trusted limits and project/core bindings before the caller publishes
    /// outside the desktop mutex. Keep the resulting publication for retries.
    pub fn prepare_project_baseline(
        &self,
        session: &CoreSession,
        request: &CaptureProjectBaselineRequest,
    ) -> Result<CapturePreparation<'_>> {
        CaptureArchiveService::new(&self.store).prepare(session, &trusted_capture_request(request)?)
    }

    /// Exact saved acknowledgment only: no archive/source opening or new publication.
    pub fn recover_project_baseline(
        &self,
        session: &CoreSession,
        request: &CaptureProjectBaselineRequest,
    ) -> Result<Option<ProjectBaselineView>> {
        let dispatch = self.store.dispatch_guard().map_err(persistence)?;
        if self
            .capture_archives()
            .recover_receipt_with_dispatch(&dispatch, session, &trusted_capture_request(request)?)?
            .is_none()
        {
            return Ok(None);
        }
        let view = self.project_baseline_view()?;
        if view.project_id != Some(request.expected_project_id) {
            return Err(Error::InvalidState(
                "The active project changed. Reopen its saved snapshot before continuing.".into(),
            ));
        }
        Ok(Some(view))
    }

    /// Exact persisted user intent only; archive recovery runs later outside desktop locks.
    pub fn pending_project_baselines(
        &self,
        session: &CoreSession,
    ) -> Result<Vec<CaptureProjectBaselineRequest>> {
        self.capture_archives()
            .pending_requests(session)?
            .into_iter()
            .map(|request| {
                if request.limits != SnapshotLimits::default() {
                    return Err(persistence(
                        "Pending capture limits are not a desktop capture profile",
                    ));
                }
                Ok(CaptureProjectBaselineRequest {
                    command_id: request.command_id,
                    expected_project_id: request.expected_project_id,
                    expected_selection_revision: request.expected_selection_revision,
                    selected_paths: request
                        .selected_paths
                        .into_iter()
                        .map(|path| {
                            path.to_str()
                                .map(str::to_owned)
                                .ok_or_else(|| persistence("Pending capture path is not UTF-8"))
                        })
                        .collect::<Result<_>>()?,
                })
            })
            .collect()
    }

    /// No source/blob IO. Borrowing preserves the exact publication after an
    /// uncertain commit. The caller must retry it instead of capturing again.
    pub fn commit_project_baseline(
        &self,
        session: &CoreSession,
        published: &PublishedCapture,
        expected_project_id: Uuid,
    ) -> Result<ProjectBaselineView> {
        if published.record().project_id != expected_project_id {
            return Err(Error::Permission(
                "Published capture belongs to a different project".into(),
            ));
        }
        CaptureArchiveService::new(&self.store).commit(session, published)?;
        let view = self.project_baseline_view()?;
        if view.project_id != Some(expected_project_id) {
            return Err(Error::InvalidState(
                "The active project changed. Reopen its saved snapshot before continuing.".into(),
            ));
        }
        Ok(view)
    }
}

fn trusted_capture_request(request: &CaptureProjectBaselineRequest) -> Result<CaptureRequest> {
    let limits = SnapshotLimits::default();
    if request.selected_paths.len() > limits.max_files
        || request
            .selected_paths
            .iter()
            .any(|path| path.is_empty() || path.len() > 4096 || path.contains('\0'))
    {
        return Err(Error::InvalidInput(
            "Selected paths exceed the project snapshot limits".into(),
        ));
    }
    Ok(CaptureRequest {
        command_id: request.command_id.clone(),
        expected_project_id: request.expected_project_id,
        expected_selection_revision: request.expected_selection_revision,
        selected_paths: request.selected_paths.iter().map(Into::into).collect(),
        limits,
    })
}

fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Actor, Command, Operation};
    use codeswitch_storage::{BlobStore, Store};
    use serde_json::json;
    use std::fs;

    #[test]
    fn ipc_cannot_supply_actor_root_limits_or_archive_metadata() {
        let request = json!({
            "commandId":"snapshot-user-command",
            "expectedProjectId":Uuid::new_v4(),
            "expectedSelectionRevision":0,
            "selectedPaths":["file with spaces.bin"]
        });
        let parsed: CaptureProjectBaselineRequest =
            serde_json::from_value(request.clone()).unwrap();
        assert_eq!(parsed.selected_paths, ["file with spaces.bin"]);
        for field in ["actor", "sourceRoot", "limits", "chunks", "coreGeneration"] {
            let mut forged = request.clone();
            forged[field] = json!("renderer supplied");
            assert!(serde_json::from_value::<CaptureProjectBaselineRequest>(forged).is_err());
        }
    }

    #[test]
    fn desktop_capture_uses_registered_project_and_returns_only_saved_summary() {
        let directory = tempfile::tempdir().unwrap();
        let key = [72; 32];
        let service =
            CoordinatorService::new(Store::open(directory.path().join("state.db"), &key).unwrap());
        let blobs = BlobStore::open(directory.path().join("blobs"), &key).unwrap();
        let session = service.begin_execution_lifecycle().unwrap();
        assert!(service
            .project_baseline_view()
            .unwrap()
            .project_id
            .is_none());
        let root = directory.path().join("source");
        fs::create_dir(&root).unwrap();
        git2::Repository::init(&root).unwrap();
        fs::write(root.join("asset with spaces.bin"), [0xff, 0x00, 0xfe, 0x41]).unwrap();
        let project = service
            .execute(Command {
                command_id: "create-capture-project".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Capture fixture".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap()
            .project
            .unwrap();
        let request = CaptureProjectBaselineRequest {
            command_id: "capture-binary-baseline".into(),
            expected_project_id: Uuid::parse_str(&project.id).unwrap(),
            expected_selection_revision: 0,
            selected_paths: vec!["asset with spaces.bin".into()],
        };
        let published = service
            .prepare_project_baseline(&session, &request)
            .unwrap()
            .publish(&blobs)
            .unwrap();
        let view = service
            .commit_project_baseline(&session, &published, request.expected_project_id)
            .unwrap();
        assert_eq!(view.selection_revision, 1);
        let capture = view.selected.as_ref().unwrap();
        assert_eq!(capture.file_count, 1);
        assert_eq!(capture.raw_bytes, 4);
        assert_eq!(capture.selected_paths, ["asset with spaces.bin"]);
        let encoded = serde_json::to_value(&view).unwrap();
        assert!(encoded["selected"].get("chunks").is_none());
        assert!(encoded["selected"].get("sourceRoot").is_none());

        // A retry authenticates the stored archive; it never recaptures changed
        // user files or creates another selected baseline.
        fs::remove_file(root.join("asset with spaces.bin")).unwrap();
        let duplicate = service
            .prepare_project_baseline(&session, &request)
            .unwrap()
            .publish(&blobs)
            .unwrap();
        let retried = service
            .commit_project_baseline(&session, &duplicate, request.expected_project_id)
            .unwrap();
        assert_eq!(serde_json::to_value(retried).unwrap(), encoded);
        assert_eq!(service.snapshot().unwrap().revision, 1);
    }
}
