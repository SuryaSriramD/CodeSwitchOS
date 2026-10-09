//! Genuine activated Store/export joins. The existing archive fixture's final
//! activation callback is a test stub, not a production readiness endorsement.
use crate::chat_export::*;
use crate::ordinary_history::reads::tests::Fixture;
use codeswitch_storage::ordinary_archive::{ArchiveConversationView, ArchiveDomainView};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn request(f: &Fixture, conversation: Uuid) -> ArchiveExportCheckpointRequest {
    ArchiveExportCheckpointRequest {
        request_id: Uuid::new_v4(),
        expected_revision: 0,
        project_id: f.project,
        expected_lifecycle_generation: 0,
        checkpoints: vec![ArchiveExportCheckpointSelector {
            conversation_id: conversation,
            checkpoint_command_id: Uuid::new_v4(),
            expected_digest: "a".repeat(64),
            expected_sources: None,
        }],
    }
}
fn normalized(
    project: Uuid,
    selected: &ArchiveExportCheckpointSelector,
    header: &ArchiveConversationView,
    _: Option<&ArchiveDomainView>,
) -> crate::Result<Vec<u8>> {
    // Pure native projection fixture; desktop tests separately exercise actual DTOs.
    serde_json::to_vec(&json!({"schema":"codeswitchos.continuation-checkpoint.evidence.v1",
        "projectId":project,"conversationId":selected.conversation_id,
        "checkpointCommandId":selected.checkpoint_command_id,"contentSha256":selected.expected_digest,
        "headerSource":{"canonicalBodySha256":format!("{:x}",Sha256::digest(&header.body))},
        "executionAvailable":false,"rawProviderEvidenceAvailable":false,"content":"Frozen checkpoint"}))
        .map_err(|e| crate::Error::Persistence(e.to_string()))
}
fn prepare(
    f: &Fixture,
    req: &ArchiveExportCheckpointRequest,
    domain: Uuid,
) -> ArchiveExportPrepared {
    f.service
        .prepare_checkpoint_export_preview(
            &f.session,
            &f.blobs,
            req,
            |_, _| Ok(Some(domain)),
            |selected, header, domain| normalized(f.project, selected, header, domain),
        )
        .unwrap()
}
fn ready(f: &Fixture, work: &ArchiveExportWork) -> ArchiveExportOperation {
    for _ in 0..4 {
        let chunk = f
            .service
            .read_chat_export_chunk(&f.session, &f.blobs, work)
            .unwrap();
        let last = chunk.final_chunk;
        if !chunk.checkpoints.is_empty() {
            assert!(chunk.rows.is_empty());
            assert_eq!(chunk.checkpoints[0].index, 0);
        }
        let view = f
            .service
            .acknowledge_chat_export_chunk(
                &f.session,
                work,
                chunk,
                ArchiveExportWriteProgress::default(),
            )
            .unwrap();
        if last {
            return view;
        }
    }
    panic!("bounded fixture failed to complete")
}
fn save_request(f: &Fixture, view: &ArchiveExportOperation) -> ArchiveExportSaveRequest {
    let ArchiveExportPhase::Ready { seal } = &view.state else {
        panic!("not ready")
    };
    ArchiveExportSaveRequest {
        request_id: Uuid::new_v4(),
        expected_revision: 0,
        project_id: f.project,
        expected_lifecycle_generation: 0,
        preview_operation_id: view.operation_id,
        expected_preview_revision: view.control_revision,
        preview_digest: seal.preview_digest.clone(),
    }
}
fn remove_header(f: &Fixture, conversation: Uuid, domain: Uuid) {
    f.service
        .ordinary_history_checkpoint(
            &f.session,
            &f.blobs,
            f.project,
            conversation,
            |_| Ok(Some(domain)),
            |header, _| {
                std::fs::remove_file(
                    f.dir
                        .path()
                        .join("blobs")
                        .join(format!("{}.blob", header.record.body.hash)),
                )
                .unwrap();
                Ok(())
            },
        )
        .unwrap();
}
fn deleting(f: &Fixture) {
    f.service
        .store
        .commit_with_inventory(
            &crate::project_lifecycle::project_lifecycle_key(f.project),
            0,
            "selected-delete",
            &json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleting"}),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
}
#[test]
fn selected_preview_and_save_retain_frozen_pages_after_source_body_loss() {
    let f = Fixture::new();
    let (original, domain) = f.live_conversation();
    let req = request(&f, original.conversation_id);
    let prepared = prepare(&f, &req, domain);
    let view = ready(&f, &prepared.work.unwrap());
    let ArchiveExportPhase::Ready { seal } = &view.state else {
        panic!()
    };
    assert_eq!(seal.format, "codeswitchos.project-evidence.v4");
    assert_eq!(seal.totals.events, 0);
    assert_eq!(seal.checkpoints.as_ref().unwrap().count, 1);
    assert!(seal
        .omissions
        .iter()
        .any(|v| v.contains("Active learned memory")));
    let selection_bytes = serde_json::to_vec(&seal.checkpoints).unwrap();
    remove_header(&f, original.conversation_id, domain);
    let duplicate = f
        .service
        .prepare_checkpoint_export_preview(
            &f.session,
            &f.blobs,
            &req,
            |_, _| panic!("duplicate cannot reread sources"),
            |_, _, _| panic!("duplicate cannot project"),
        )
        .unwrap();
    assert!(duplicate.work.is_none());
    let saved = f
        .service
        .prepare_chat_export_save(&f.session, &save_request(&f, &view))
        .unwrap();
    assert!(saved.work.is_some());
    assert_eq!(saved.operation.operation_kind, ArchiveExportKind::Save);
    let historical = f
        .service
        .inspect_chat_export(
            &f.session,
            &ArchiveExportInspectRequest {
                project_id: f.project,
                operation_id: req.request_id,
            },
        )
        .unwrap()
        .unwrap();
    let ArchiveExportPhase::Ready { seal } = &historical.state else {
        panic!()
    };
    assert_eq!(
        serde_json::to_vec(&seal.checkpoints).unwrap(),
        selection_bytes
    );
}
#[test]
fn original_save_retry_precedes_deletion_but_new_save_and_source_reads_refuse() {
    let f = Fixture::new();
    let (original, domain) = f.live_conversation();
    let req = request(&f, original.conversation_id);
    let view = ready(&f, &prepare(&f, &req, domain).work.unwrap());
    let save = save_request(&f, &view);
    assert!(f
        .service
        .prepare_chat_export_save(&f.session, &save)
        .unwrap()
        .work
        .is_some());
    deleting(&f);
    assert!(f
        .service
        .prepare_chat_export_save(&f.session, &save)
        .unwrap()
        .work
        .is_none());
    let mut next = save.clone();
    next.request_id = Uuid::new_v4();
    assert!(f
        .service
        .prepare_chat_export_save(&f.session, &next)
        .is_err());
    assert!(f
        .service
        .prepare_checkpoint_export_preview(
            &f.session,
            &f.blobs,
            &request(&f, original.conversation_id),
            |_, _| panic!("deleting source"),
            |_, _, _| panic!("deleting source")
        )
        .is_err());
}
#[test]
fn missing_or_changed_frozen_page_prevents_save_without_reprojecting_sources() {
    for change in ["missing", "changed", "origin"] {
        let f = Fixture::new();
        let (original, domain) = f.live_conversation();
        let req = request(&f, original.conversation_id);
        let view = ready(&f, &prepare(&f, &req, domain).work.unwrap());
        let key = format!("ordinary-chat.export-selection.v1:{}:00", req.request_id);
        let sql=match change {
            "missing"=>format!("DELETE FROM projections WHERE projection_key='{key}'"),
            "changed"=>format!("UPDATE projections SET value_json='{{}}' WHERE projection_key='{key}'"),
            _=>format!("UPDATE data_inventory_records SET origin_command_id='foreign' WHERE record_kind='projection' AND record_id='{key}'"),
        };
        f.corrupt(&sql);
        assert!(
            f.service
                .prepare_chat_export_save(&f.session, &save_request(&f, &view))
                .is_err(),
            "{change}"
        );
    }
}
#[test]
fn invalid_selection_or_native_projection_never_creates_an_export() {
    let f = Fixture::new();
    let (original, domain) = f.live_conversation();
    for count in [0, 17] {
        let mut req = request(&f, original.conversation_id);
        req.checkpoints = vec![req.checkpoints[0].clone(); count];
        assert!(f
            .service
            .prepare_checkpoint_export_preview(
                &f.session,
                &f.blobs,
                &req,
                |_, _| panic!(),
                |_, _, _| panic!()
            )
            .is_err());
        assert!(f
            .service
            .inspect_chat_export(
                &f.session,
                &ArchiveExportInspectRequest {
                    project_id: f.project,
                    operation_id: req.request_id
                }
            )
            .unwrap()
            .is_none());
    }
    let req = request(&f, original.conversation_id);
    assert!(f
        .service
        .prepare_checkpoint_export_preview(
            &f.session,
            &f.blobs,
            &req,
            |_, _| Ok(Some(domain)),
            |_, _, _| Ok(vec![b'x'; 512 * 1024 + 1])
        )
        .is_err());
    assert!(f
        .service
        .inspect_chat_export(
            &f.session,
            &ArchiveExportInspectRequest {
                project_id: f.project,
                operation_id: req.request_id
            }
        )
        .unwrap()
        .is_none());
}
#[test]
fn original_source_loss_and_core_revoke_cannot_publish_partial_selection() {
    let f = Fixture::new();
    let (original, domain) = f.live_conversation();
    let req = request(&f, original.conversation_id);
    assert!(f
        .service
        .prepare_checkpoint_export_preview(
            &f.session,
            &f.blobs,
            &req,
            |_, _| Ok(Some(domain)),
            |selected, header, handoff| {
                let value = normalized(f.project, selected, header, handoff)?;
                std::fs::remove_file(
                    f.dir
                        .path()
                        .join("blobs")
                        .join(format!("{}.blob", header.record.body.hash)),
                )
                .unwrap();
                Ok(value)
            }
        )
        .is_err());
    assert!(f
        .service
        .inspect_chat_export(
            &f.session,
            &ArchiveExportInspectRequest {
                project_id: f.project,
                operation_id: req.request_id
            }
        )
        .unwrap()
        .is_none());
    let _current = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .prepare_checkpoint_export_preview(
            &f.session,
            &f.blobs,
            &req,
            |_, _| panic!(),
            |_, _, _| panic!()
        )
        .is_err());
}

#[path = "ordinary_history_checkpoint_export_selection_tests.rs"]
mod selection_tests;
