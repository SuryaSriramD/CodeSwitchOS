//! New commit attribution only. Original paths are opaque excluded references;
//! expected chunk references do not claim that every physical blob exists.
use super::*;
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, InventoryResource,
};
use std::collections::BTreeMap;

pub(super) fn publication_event(stored: &StoredCapture) -> serde_json::Value {
    serde_json::json!({
        "captureId":stored.capture.capture_id, "snapshotId":stored.capture.snapshot_id,
        "captureDigest":stored.capture.capture_digest, "selectionRevision":stored.selection.revision,
        "fileCount":stored.capture.file_count, "rawBytes":stored.capture.raw_bytes,
    })
}
pub(super) fn authenticated_publication(
    store: &Store,
    id: Uuid,
    expected_command: Option<&str>,
) -> Result<StoredCapture> {
    let key = capture_key(id);
    let command = store
        .latest_command_id(&key)
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    if expected_command.is_some_and(|expected| expected != command) {
        return Err(integrity());
    }
    let proof = store
        .load_command_evidence(&key, &command)
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    let stored: StoredCapture =
        serde_json::from_value(proof.projection.clone()).map_err(persistence)?;
    validate_stored(&stored)?;
    let current = store
        .load_projection(&key)
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    if stored.capture.capture_id != id
        || current.revision != 1
        || current.value != proof.projection
        || proof.result.revision != 1
        || proof.events.len() != 1
        || proof.events[0].project_id != stored.capture.project_id.to_string()
        || proof.events[0].kind != "baselineCaptured"
        || proof.events[0].payload != publication_event(&stored)
    {
        return Err(integrity());
    }
    Ok(stored)
}
pub(super) fn authenticate_selection(
    service: &CaptureArchiveService<'_>,
    project: Uuid,
) -> Result<()> {
    if let Some(selection) = service.selection(project)? {
        let saved = authenticated_publication(service.store, selection.capture_id, None)?;
        if saved.selection != selection {
            return Err(integrity());
        }
    }
    Ok(())
}
pub(super) fn commit_inventory(
    project: &Project,
    stored: Option<&StoredCapture>,
    updates: &[ProjectionUpdate],
    events: usize,
) -> Result<CommitInventory> {
    let mut attribution = crate::service::projects::project_inventory(project);
    if let Some(stored) = stored {
        validate_stored(stored)?;
        if stored.capture.project_id.to_string() != project.id
            || stored.capture.source_root != std::path::Path::new(&project.root_path)
        {
            return Err(integrity());
        }
        // Repeated identical chunks share one physical resource; conflicting
        // sizes for the same identity are corruption rather than deduplication.
        let mut chunks = BTreeMap::new();
        for chunk in &stored.capture.chunks {
            let resource = InventoryResource::blob(chunk);
            if chunks
                .insert(chunk.hash.clone(), resource.clone())
                .is_some_and(|old| old != resource)
            {
                return Err(integrity());
            }
        }
        attribution.resources.extend(chunks.into_values());
    }
    let mut inventory = CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        events: vec![attribution.clone(); events],
        companions: BTreeMap::new(),
    };
    for update in updates {
        let value = if update.key == journal::INDEX_KEY {
            InventoryAttribution {
                ownership: InventoryOwnership {
                    application: true,
                    projects: vec![],
                },
                resources: vec![],
            }
        } else if stored.is_some_and(|s| {
            update.key == selection_key(s.capture.project_id)
                || update.key == journal::key(s.capture.capture_id)
        }) {
            attribution.clone()
        } else {
            return Err(integrity());
        };
        if inventory
            .companions
            .insert(update.key.clone(), value)
            .is_some()
        {
            return Err(integrity());
        }
    }
    Ok(inventory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_storage::{InventoryResourceKind, NewEvent};
    use serde_json::json;

    #[test]
    fn maximum_capture_reference_and_selection_metadata_fit_atomic_commit_and_both_readers() {
        // Metadata-only bound fixture: no 4 GiB source or archive is allocated.
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("maximum.db"), &[91; 32]).unwrap();
        let project = Project {
            id: Uuid::new_v4().to_string(),
            name: "Maximum metadata fixture".into(),
            root_path: format!("/{}", "x".repeat(4095)),
            created_at: "2026-09-17T00:00:00Z".into(),
        };
        let request = CaptureRequest {
            command_id: "maximum-capture-metadata".into(),
            expected_project_id: project.id.parse().unwrap(),
            expected_selection_revision: 0,
            selected_paths: (0..255)
                .map(|n| PathBuf::from(format!("p{n:03}/{}", "x".repeat(4090))))
                .collect(),
            limits: SnapshotLimits {
                max_file_bytes: 1024 * 1024 * 1024,
                max_total_bytes: 4 * 1024 * 1024 * 1024,
                max_files: 100_000,
            },
        };
        validate_request(&request).unwrap();
        assert!(serde_json::to_vec(&request).unwrap().len() > 1_040_000);
        let encoded =
            request.limits.max_total_bytes + SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES as u64 + 16;
        assert_eq!(
            encoded.div_ceil(CAPTURE_CHUNK_BYTES as u64),
            MAX_CHUNKS as u64
        );
        let capture = CaptureRecord {
            revision: 1,
            capture_id: capture_id(&request),
            project_id: request.expected_project_id,
            source_root: PathBuf::from(&project.root_path),
            source_head: Some("a".repeat(40)),
            selected_paths: request
                .selected_paths
                .iter()
                .map(|p| p.to_str().unwrap().into())
                .collect(),
            snapshot_id: "b".repeat(64),
            capture_digest: "c".repeat(64),
            archive_digest: "d".repeat(64),
            encoded_bytes: encoded,
            raw_bytes: request.limits.max_total_bytes,
            file_count: request.limits.max_files,
            limits: request.limits,
            chunks: (0..MAX_CHUNKS)
                .map(|n| BlobRef {
                    hash: format!("{:x}", Sha256::digest(n.to_le_bytes())),
                    size: if n + 1 == MAX_CHUNKS {
                        encoded - (n * CAPTURE_CHUNK_BYTES) as u64
                    } else {
                        CAPTURE_CHUNK_BYTES as u64
                    },
                })
                .collect(),
            format_version: SNAPSHOT_ARCHIVE_VERSION,
        };
        let stored = StoredCapture {
            selection: BaselineSelection {
                revision: 1,
                project_id: capture.project_id,
                capture_id: capture.capture_id,
                snapshot_id: capture.snapshot_id.clone(),
                capture_digest: capture.capture_digest.clone(),
            },
            capture,
            request_digest: digest(&request).unwrap(),
        };
        validate_stored(&stored).unwrap();
        let journal_key = journal::key(stored.capture.capture_id);
        let mut journal = json!({"revision":1,"captureId":stored.capture.capture_id,"request":request,
            "requestDigest":stored.request_digest,"project":project,
            "projectGuard":{"key":PROJECTION_KEY,"expected_revision":1},"phase":{"state":"preparing"}});
        store
            .commit(&journal_key, 0, "maximum-intent", &journal, &[])
            .unwrap();
        journal["revision"] = json!(2);
        journal["phase"] = json!({"state":"publishing","publication":stored});
        let staged = commit_inventory(&project, Some(&stored), &[], 0).unwrap();
        assert_eq!(staged.primary.resources.len(), 516);
        assert!(serde_json::to_vec(&staged).unwrap().len() < 1024 * 1024);
        store
            .commit_with_inventory(
                &journal_key,
                1,
                "maximum-stage",
                &journal,
                &[],
                &[],
                &[],
                &staged,
            )
            .unwrap();
        journal["revision"] = json!(3);
        journal["phase"] = json!({"state":"committed"});
        let updates = [
            ProjectionUpdate {
                key: selection_key(stored.capture.project_id),
                expected_revision: 0,
                value: serde_json::to_value(&stored.selection).unwrap(),
            },
            ProjectionUpdate {
                key: journal_key,
                expected_revision: 2,
                value: journal,
            },
            ProjectionUpdate {
                key: journal::INDEX_KEY.into(),
                expected_revision: 0,
                value: json!({"revision":1,"captures":[]}),
            },
        ];
        let final_inventory = commit_inventory(&project, Some(&stored), &updates, 1).unwrap();
        assert_eq!(final_inventory.primary.resources.len(), 516);
        assert!(serde_json::to_vec(&final_inventory).unwrap().len() < 1024 * 1024);
        // These actual commits enforce Store's unchanged combined 8 MiB bound.
        store
            .commit_with_inventory(
                &capture_key(stored.capture.capture_id),
                0,
                &request.command_id,
                &serde_json::to_value(&stored).unwrap(),
                &[NewEvent::new(
                    &project.id,
                    "baselineCaptured",
                    publication_event(&stored),
                )],
                &updates,
                &[],
                &final_inventory,
            )
            .unwrap();
        let whole = store.project_deletion_inventory(&project.id).unwrap();
        assert_eq!(whole.resources.len(), 516);
        assert_eq!(
            whole
                .resources
                .iter()
                .filter(|r| r.resource.kind == InventoryResourceKind::Blob)
                .count(),
            515
        );
        let mut scan = store.begin_deletion_inventory(&project.id).unwrap();
        let mut resources = Vec::new();
        loop {
            let page = scan.next_page(128).unwrap();
            resources.extend(page.resources);
            if page.complete {
                break;
            }
        }
        assert_eq!(resources, whole.resources);
    }
}
