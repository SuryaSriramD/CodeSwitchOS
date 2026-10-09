use super::*;
use codeswitch_storage::ordinary_archive::{ArchiveRecordChange, ArchiveRecordRead};

fn observed(f: &Fixture, conversation: Uuid, domain: Uuid) -> ArchiveExportCheckpointSources {
    let ArchiveRecordRead::Present(value) = f
        .service
        .ordinary_history_checkpoint(
            &f.session,
            &f.blobs,
            f.project,
            conversation,
            |_| Ok(Some(domain)),
            |header, domain| {
                let source = |epoch, revision: u64, lifecycle: u64, body: &[u8]| {
                    ArchiveExportCheckpointSource {
                        epoch,
                        revision: revision.to_string(),
                        lifecycle_revision: lifecycle.to_string(),
                        canonical_body_sha256: format!("{:x}", Sha256::digest(body)),
                        canonical_body_bytes: body.len().to_string(),
                    }
                };
                Ok(ArchiveExportCheckpointSources {
                    header: source(
                        header.epoch,
                        header.revision,
                        header.lifecycle_revision,
                        &header.body,
                    ),
                    handoff: domain
                        .map(|v| source(v.epoch, v.revision, v.lifecycle_revision, &v.body)),
                })
            },
        )
        .unwrap()
    else {
        panic!()
    };
    value
}
fn no_operation(f: &Fixture, request: &ArchiveExportCheckpointRequest) {
    assert!(f
        .service
        .inspect_chat_export(
            &f.session,
            &ArchiveExportInspectRequest {
                project_id: f.project,
                operation_id: request.request_id,
            }
        )
        .unwrap()
        .is_none());
}
#[test]
fn absent_source_expectations_preserve_exact_old_selector_bytes() {
    let old = r#"{"conversationId":"10000000-0000-4000-8000-000000000001","checkpointCommandId":"20000000-0000-4000-8000-000000000002","expectedDigest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
    let value: ArchiveExportCheckpointSelector = serde_json::from_str(old).unwrap();
    assert!(value.expected_sources.is_none());
    assert_eq!(serde_json::to_string(&value).unwrap(), old);
}
#[test]
fn exact_searched_sources_survive_original_retry_and_save_after_source_loss() {
    let f = Fixture::new();
    let (original, domain) = f.live_conversation();
    let mut req = request(&f, original.conversation_id);
    req.checkpoints[0].expected_sources = Some(observed(&f, original.conversation_id, domain));
    let prepared = prepare(&f, &req, domain);
    let view = ready(&f, &prepared.work.unwrap());
    assert_eq!(
        view.checkpoints.as_ref().unwrap().selectors,
        req.checkpoints
    );
    remove_header(&f, original.conversation_id, domain);
    let duplicate = f
        .service
        .prepare_checkpoint_export_preview(
            &f.session,
            &f.blobs,
            &req,
            |_, _| panic!("original receipt precedes body read"),
            |_, _, _| panic!("no reprojection"),
        )
        .unwrap();
    assert!(duplicate.work.is_none());
    assert_eq!(
        duplicate.operation.checkpoints.as_ref().unwrap().selectors,
        req.checkpoints
    );
    let mut changed = req.clone();
    changed.checkpoints[0]
        .expected_sources
        .as_mut()
        .unwrap()
        .header
        .revision = "999".into();
    assert!(f
        .service
        .prepare_checkpoint_export_preview(
            &f.session,
            &f.blobs,
            &changed,
            |_, _| panic!(),
            |_, _, _| panic!()
        )
        .is_err());
    let saved = f
        .service
        .prepare_chat_export_save(&f.session, &save_request(&f, &view))
        .unwrap();
    assert_eq!(
        saved.operation.checkpoints.as_ref().unwrap().selectors,
        req.checkpoints
    );
}
#[test]
fn genuine_header_advance_refuses_old_selection_before_projection_or_publication() {
    let f = Fixture::new();
    let (original, domain) = f.live_conversation();
    let mut req = request(&f, original.conversation_id);
    req.checkpoints[0].expected_sources = Some(observed(&f, original.conversation_id, domain));
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        let ArchiveRecordRead::Present(mut header) = f
            .service
            .store
            .read_archive_conversation(&gate, &f.blobs, f.project, original.conversation_id)
            .unwrap()
        else {
            panic!()
        };
        // Real original update changes only catalogue bookkeeping; identical
        // checkpoint body bytes must not erase the selected revision fence.
        header.record.catalog.updated_at += 1;
        f.service
            .store
            .publish_archive_update(
                &gate,
                &f.blobs,
                Uuid::new_v4(),
                original.request_id,
                f.project,
                &[ArchiveRecordChange::Conversation {
                    expected_revision: header.revision,
                    record: header.record,
                }],
                &[],
            )
            .unwrap();
    }
    assert!(f
        .service
        .prepare_checkpoint_export_preview(
            &f.session,
            &f.blobs,
            &req,
            |_, _| Ok(Some(domain)),
            |_, _, _| panic!("stale selection must refuse before projection")
        )
        .is_err());
    no_operation(&f, &req);
    req.checkpoints[0].expected_sources = Some(observed(&f, original.conversation_id, domain));
    assert!(prepare(&f, &req, domain).work.is_some());
}
#[test]
fn active_source_expectations_cannot_substitute_domain_hash_epoch_or_lifecycle() {
    let f = Fixture::new();
    let (original, domain) = f.live_conversation();
    let exact = observed(&f, original.conversation_id, domain);
    for field in 0..6 {
        let mut req = request(&f, original.conversation_id);
        let mut expected = exact.clone();
        match field {
            0 => expected.handoff = None,
            1 => expected.handoff.as_mut().unwrap().revision = "999".into(),
            2 => expected.header.canonical_body_sha256 = "f".repeat(64),
            3 => {
                expected.header.epoch = Uuid::new_v4();
                expected.handoff.as_mut().unwrap().epoch = expected.header.epoch;
            }
            4 => {
                expected.header.lifecycle_revision = "999".into();
                expected.handoff.as_mut().unwrap().lifecycle_revision = "999".into();
            }
            5 => expected.header.canonical_body_bytes = "999".into(),
            _ => unreachable!(),
        }
        req.checkpoints[0].expected_sources = Some(expected);
        assert!(f
            .service
            .prepare_checkpoint_export_preview(
                &f.session,
                &f.blobs,
                &req,
                |_, _| Ok(Some(domain)),
                |_, _, _| panic!("mismatch must precede projection")
            )
            .is_err());
        no_operation(&f, &req);
    }
}
#[test]
fn malformed_or_overflowing_source_counters_refuse_without_source_callback() {
    let f = Fixture::new();
    let (original, domain) = f.live_conversation();
    for value in ["01", "-1", "18446744073709551616", "0"] {
        let mut req = request(&f, original.conversation_id);
        let mut expected = observed(&f, original.conversation_id, domain);
        expected.header.revision = value.into();
        req.checkpoints[0].expected_sources = Some(expected);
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
        no_operation(&f, &req);
    }
}
