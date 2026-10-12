use super::*;
use crate::chat_export::*;
use crate::learning::memory::LearningMemoryOperation;
fn request(
    f: &Fixture,
    record: Option<&codeswitch_storage::NativeMemoryControlRecord>,
    active: bool,
) -> ArchiveExportMemoryRequest {
    ArchiveExportMemoryRequest {
        request_id: Uuid::new_v4(),
        expected_revision: 0,
        project_id: f.project,
        expected_lifecycle_generation: 0,
        active_selection_revision: active.then(|| {
            f.service
                .active_learning(&f.session, f.project)
                .unwrap()
                .revision
        }),
        controls: record
            .into_iter()
            .map(|r| ArchiveExportMemorySelector {
                proposal: r.proposal,
                original: r.original,
                revision: r.revision,
                candidate: r.candidate.clone(),
            })
            .collect(),
    }
}
fn warm(f: &Fixture, r: &ArchiveExportMemoryRequest) {
    let mut owner = f
        .service
        .prepare_memory_export_preview_inspection(&f.session, r)
        .unwrap();
    for _ in 0..5000 {
        match owner.as_mut() {
            None => return,
            Some(v) if v.complete() => return,
            Some(v) => {
                f.service
                    .advance_memory_export_inspection(&f.session, v)
                    .unwrap();
            }
        }
    }
    panic!("memory export inspection did not finish");
}
fn ready(
    f: &Fixture,
    r: &ArchiveExportMemoryRequest,
) -> (ArchiveExportOperation, Vec<serde_json::Value>) {
    warm(f, r);
    let prepared = f
        .service
        .prepare_memory_export_preview(&f.session, &f.blobs, r)
        .unwrap();
    let work = prepared.work.unwrap();
    let mut entries = vec![];
    for _ in 0..5000 {
        let chunk = f
            .service
            .read_chat_export_chunk(&f.session, &f.blobs, &work)
            .unwrap();
        entries.extend(
            chunk
                .memory
                .iter()
                .map(|v| serde_json::from_slice::<serde_json::Value>(&v.normalized).unwrap()),
        );
        let done = chunk.final_chunk;
        let result = f
            .service
            .acknowledge_chat_export_chunk(
                &f.session,
                &work,
                chunk,
                ArchiveExportWriteProgress::default(),
            )
            .unwrap();
        if done {
            return (result, entries);
        }
    }
    panic!("export did not finish");
}
fn save(preview: &ArchiveExportOperation) -> ArchiveExportSaveRequest {
    let ArchiveExportPhase::Ready { seal } = &preview.state else {
        panic!("not ready")
    };
    ArchiveExportSaveRequest {
        request_id: Uuid::new_v4(),
        expected_revision: 0,
        project_id: preview.project_id,
        expected_lifecycle_generation: preview.lifecycle_generation,
        preview_operation_id: preview.operation_id,
        expected_preview_revision: preview.control_revision,
        preview_digest: seal.preview_digest.clone(),
    }
}
#[test]
fn actual_memory_preview_separates_active_text_and_exact_historical_control_and_replays_original_only(
) {
    let f = Fixture::new();
    context_delivery::promote(&f);
    let enabled = memory_controls::apply(&f, LearningMemoryOperation::Enable)
        .record
        .unwrap();
    let r = request(&f, Some(&enabled), true);
    let (preview, entries) = ready(&f, &r);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["kind"], "activeLearningSelection");
    assert_eq!(entries[0]["manifest"]["sources"][0]["included"], true);
    assert!(!entries[0]["includedContext"].as_str().unwrap().is_empty());
    assert_eq!(entries[1]["kind"], "historicalMemoryControl");
    assert_eq!(
        entries[1]["record"]["original"],
        enabled.original.to_string()
    );
    assert!(entries[1].get("includedContext").is_none());
    let save = save(&preview);
    assert!(f
        .service
        .prepare_chat_export_save(&f.session, &save)
        .is_err());
    let prepared = f
        .service
        .prepare_chat_export_save_with_blobs(&f.session, &f.blobs, &save)
        .unwrap();
    assert!(prepared.work.is_some());
    let original = f
        .service
        .prepare_chat_export_save_with_blobs(&f.session, &f.blobs, &save)
        .unwrap();
    assert!(original.work.is_none());
    assert_eq!(original.operation.operation_id, save.request_id);
    let duplicate = f
        .service
        .prepare_memory_export_preview(&f.session, &f.blobs, &r)
        .unwrap();
    assert!(duplicate.work.is_none());
    assert_eq!(duplicate.operation.operation_id, preview.operation_id);
}
#[test]
fn control_drift_refuses_new_save_but_does_not_replay_or_replace_original_preview() {
    let f = Fixture::new();
    context_delivery::promote(&f);
    let enabled = memory_controls::apply(&f, LearningMemoryOperation::Enable)
        .record
        .unwrap();
    let r = request(&f, Some(&enabled), true);
    let (preview, _) = ready(&f, &r);
    let save = save(&preview);
    memory_controls::apply(&f, LearningMemoryOperation::Disable);
    assert!(f
        .service
        .prepare_chat_export_save_with_blobs(&f.session, &f.blobs, &save)
        .is_err());
    assert!(f
        .service
        .inspect_chat_export(
            &f.session,
            &ArchiveExportInspectRequest {
                project_id: f.project,
                operation_id: save.request_id
            }
        )
        .unwrap()
        .is_none());
    assert!(f
        .service
        .prepare_memory_export_preview_inspection(&f.session, &r)
        .unwrap()
        .is_none());
    assert!(f
        .service
        .prepare_memory_export_preview(&f.session, &f.blobs, &r)
        .unwrap()
        .work
        .is_none());
}
#[test]
fn source_blob_loss_refuses_preview_bound_save_without_substituting_new_context() {
    let f = Fixture::new();
    context_delivery::promote(&f);
    let r = request(&f, None, true);
    let (preview, _) = ready(&f, &r);
    let context = f
        .service
        .prepare_active_learning_context(&f.session, f.project, &f.blobs)
        .unwrap();
    let metadata = &context.manifest().sources[0].source.metadata;
    std::fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", metadata.hash)),
    )
    .unwrap();
    assert!(f
        .service
        .prepare_chat_export_save_with_blobs(&f.session, &f.blobs, &save(&preview))
        .is_err());
    assert!(f
        .service
        .prepare_memory_export_preview(&f.session, &f.blobs, &r)
        .unwrap()
        .work
        .is_none());
}
#[test]
fn changed_inline_original_page_and_wrong_control_version_cannot_create_save() {
    let f = Fixture::new();
    let disabled = memory_controls::apply(&f, LearningMemoryOperation::Disable)
        .record
        .unwrap();
    let r = request(&f, Some(&disabled), false);
    let (preview, _) = ready(&f, &r);
    let mut wrong = r.clone();
    wrong.request_id = Uuid::new_v4();
    wrong.controls[0].revision += 1;
    assert!(f
        .service
        .prepare_memory_export_preview(&f.session, &f.blobs, &wrong)
        .is_err());
    let db = context_delivery::db(&f);
    db.execute("UPDATE projections SET value_json=json_set(value_json,'$.normalized','{}') WHERE projection_key=?1",[format!("ordinary-chat.export-memory-selection.v1:{}:00",r.request_id)]).unwrap();
    assert!(f
        .service
        .prepare_chat_export_save_with_blobs(&f.session, &f.blobs, &save(&preview))
        .is_err());
}

#[test]
fn active_export_requires_native_current_selection_proof_before_memory_activation() {
    let f = Fixture::new();
    context_delivery::promote(&f);
    let r = request(&f, None, true);
    warm(&f, &r);
    let db = context_delivery::db(&f);
    let before: String = db
        .query_row(
            "SELECT value_json FROM projections WHERE projection_key=?1",
            [key(f.project)],
            |row| row.get(0),
        )
        .unwrap();
    // A same-value UPDATE may not change any SQLite page or data_version.
    // Change actual stored bytes without changing the decoded selection.
    assert_eq!(
        db.execute(
            "UPDATE projections SET value_json=value_json || ' ' WHERE projection_key=?1",
            [key(f.project)],
        )
        .unwrap(),
        1
    );
    let after: String = db
        .query_row(
            "SELECT value_json FROM projections WHERE projection_key=?1",
            [key(f.project)],
            |row| row.get(0),
        )
        .unwrap();
    assert_ne!(before, after);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&before).unwrap(),
        serde_json::from_str::<serde_json::Value>(&after).unwrap()
    );
    // Ordinary legacy context remains a distinct compatibility path. An export
    // claiming a current selection must reprove the native current cut.
    assert!(f
        .service
        .prepare_active_learning_context(&f.session, f.project, &f.blobs)
        .is_ok());
    assert!(f
        .service
        .prepare_memory_export_preview(&f.session, &f.blobs, &r)
        .is_err());
    assert!(f
        .service
        .inspect_chat_export(
            &f.session,
            &ArchiveExportInspectRequest {
                project_id: f.project,
                operation_id: r.request_id
            }
        )
        .unwrap()
        .is_none());
}
#[test]
fn lifecycle_change_cannot_save_a_frozen_memory_preview() {
    use crate::project_lifecycle::{
        project_lifecycle_key, ProjectLifecycle, ProjectLifecycleState,
    };
    let f = Fixture::new();
    context_delivery::promote(&f);
    let r = request(&f, None, true);
    let (preview, _) = ready(&f, &r);
    f.service
        .store
        .commit_with_inventory(
            &project_lifecycle_key(f.project),
            0,
            &Uuid::new_v4().to_string(),
            &serde_json::to_value(ProjectLifecycle {
                schema_version: 1,
                project_id: f.project,
                generation: 1,
                state: ProjectLifecycleState::Deleting,
            })
            .unwrap(),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    assert!(f
        .service
        .prepare_chat_export_save_with_blobs(&f.session, &f.blobs, &save(&preview))
        .is_err());
}
