use super::*;
use crate::{
    chat_evidence::*, execution::CoreSession, service::CoordinatorService, Actor, Command,
    Operation, Provider,
};
use codeswitch_storage::{BlobStore, Store};
use serde_json::json;
use uuid::Uuid;

struct Fixture {
    _dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    blobs: BlobStore,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[75; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Export fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[75; 32]).unwrap();
        Self {
            _dir: dir,
            service,
            session,
            blobs,
            project,
        }
    }
    fn append(&self, n: usize) {
        self.service
            .append_chat_evidence(
                &self.session,
                &self.blobs,
                &AppendChatEvidence {
                    command_id: Uuid::new_v4(),
                    expected_revision: 0,
                    identity: ChatEvidenceIdentity {
                        project_id: self.project,
                        conversation_id: Uuid::new_v4(),
                        turn_id: Uuid::new_v4(),
                        originating_request_id: Uuid::new_v4(),
                        run_id: None,
                        provider: Provider::Codex,
                        native_session_id: None,
                        account_binding: None,
                        runtime_version: None,
                        runtime_fingerprint: None,
                        requested_model: None,
                        effective_model: None,
                        requested_effort: None,
                        effective_effort: None,
                        admission_id: None,
                    },
                    observations: vec![ChatObservationInput {
                        event_id: Uuid::new_v4(),
                        source_event_id: None,
                        data: ChatEvidenceData::UserMessage {
                            text: format!("Original event {n}"),
                        },
                        normalized_pre_redacted: false,
                        raw: RawChatEvidenceInput::Captured {
                            value: json!({"observed":n,"authorization":"Bearer abcdef1234567890"}),
                            pre_redacted: false,
                        },
                    }],
                },
            )
            .unwrap();
    }
    fn request(&self) -> ArchiveExportPreviewRequest {
        ArchiveExportPreviewRequest {
            request_id: Uuid::new_v4(),
            expected_revision: 0,
            project_id: self.project,
            expected_lifecycle_generation: 0,
        }
    }
    fn ready(&self, work: &ArchiveExportWork) -> ArchiveExportOperation {
        loop {
            let chunk = self
                .service
                .read_chat_export_chunk(&self.session, &self.blobs, work)
                .unwrap();
            let last = chunk.final_chunk;
            let result = self
                .service
                .acknowledge_chat_export_chunk(
                    &self.session,
                    work,
                    chunk,
                    ArchiveExportWriteProgress::default(),
                )
                .unwrap();
            if last {
                return result;
            }
        }
    }
    fn save_request(&self, preview: &ArchiveExportOperation) -> ArchiveExportSaveRequest {
        let ArchiveExportPhase::Ready { seal } = &preview.state else {
            panic!("preview not ready")
        };
        ArchiveExportSaveRequest {
            request_id: Uuid::new_v4(),
            expected_revision: 0,
            project_id: self.project,
            expected_lifecycle_generation: 0,
            preview_operation_id: preview.operation_id,
            expected_preview_revision: preview.control_revision,
            preview_digest: seal.preview_digest.clone(),
        }
    }
    fn deleting(&self) {
        self.service.store.commit(&crate::project_lifecycle::project_lifecycle_key(self.project),0,"delete",&json!({"schema_version":1,"project_id":self.project,"generation":1,"state":"deleting"}),&[]).unwrap();
    }
}

#[test]
fn fixed_watermark_covers_more_than_one_page_and_excludes_later_conversations() {
    let f = Fixture::new();
    for n in 0..137 {
        f.append(n);
    }
    let req = f.request();
    let prepared = f
        .service
        .prepare_chat_export_preview(&f.session, &req)
        .unwrap();
    f.append(999);
    let ready = f.ready(&prepared.work.unwrap());
    let ArchiveExportPhase::Ready { seal } = &ready.state else {
        panic!()
    };
    assert_eq!(seal.totals.events, 137);
    assert_eq!(seal.totals.captured_raw_references, 137);
    assert_eq!(seal.through_sequence, prepared.operation.watermark);
    assert_eq!(ready.progress.after_sequence, seal.through_sequence);
    assert!(!ready.execution_available);
    let retry = f
        .service
        .prepare_chat_export_preview(&f.session, &req)
        .unwrap();
    assert!(retry.work.is_none());
    assert_eq!(retry.operation.control_revision, ready.control_revision);
    let mut changed = req.clone();
    changed.expected_lifecycle_generation = 3;
    assert!(f
        .service
        .prepare_chat_export_preview(&f.session, &changed)
        .is_err());
}

#[test]
fn progress_does_not_starve_exact_cancel_and_dropped_chunk_cannot_advance() {
    let f = Fixture::new();
    for n in 0..17 {
        f.append(n);
    }
    let prepared = f
        .service
        .prepare_chat_export_preview(&f.session, &f.request())
        .unwrap();
    let work = prepared.work.unwrap();
    let first = f
        .service
        .read_chat_export_chunk(&f.session, &f.blobs, &work)
        .unwrap();
    let abandoned = f
        .service
        .read_chat_export_chunk(&f.session, &f.blobs, &work)
        .unwrap();
    let progressed = f
        .service
        .acknowledge_chat_export_chunk(
            &f.session,
            &work,
            first,
            ArchiveExportWriteProgress::default(),
        )
        .unwrap();
    assert_eq!(
        progressed.control_revision,
        prepared.operation.control_revision
    );
    assert!(progressed.progress.revision > prepared.operation.progress.revision);
    assert!(f
        .service
        .acknowledge_chat_export_chunk(
            &f.session,
            &work,
            abandoned,
            ArchiveExportWriteProgress::default()
        )
        .is_err());
    let req = ArchiveExportCancelRequest {
        request_id: Uuid::new_v4(),
        expected_revision: prepared.operation.control_revision,
        project_id: f.project,
        operation_id: work.operation_id(),
    };
    let cancelled = f.service.cancel_chat_export(&f.session, &req).unwrap();
    assert_eq!(cancelled.state, ArchiveExportPhase::CancelRequested);
    assert!(f
        .service
        .read_chat_export_chunk(&f.session, &f.blobs, &work)
        .is_err());
    let ended = f
        .service
        .finish_chat_export_work(
            &f.session,
            &work,
            ArchiveExportEnd::Cancelled,
            false,
            ArchiveExportWriteProgress::default(),
        )
        .unwrap();
    assert_eq!(
        ended.state,
        ArchiveExportPhase::Cancelled { partial: false }
    );
    assert_eq!(
        f.service
            .cancel_chat_export(&f.session, &req)
            .unwrap()
            .control_revision,
        ended.control_revision
    );
    let mut changed = req;
    changed.expected_revision += 1;
    assert!(f.service.cancel_chat_export(&f.session, &changed).is_err());
}

#[test]
fn incomplete_or_changed_preview_never_issues_output_owner() {
    let f = Fixture::new();
    let p = f
        .service
        .prepare_chat_export_preview(&f.session, &f.request())
        .unwrap();
    let mut save = ArchiveExportSaveRequest {
        request_id: Uuid::new_v4(),
        expected_revision: 0,
        project_id: f.project,
        expected_lifecycle_generation: 0,
        preview_operation_id: p.operation.operation_id,
        expected_preview_revision: p.operation.control_revision,
        preview_digest: "a".repeat(64),
    };
    assert!(f
        .service
        .prepare_chat_export_save(&f.session, &save)
        .is_err());
    let ready = f.ready(&p.work.unwrap());
    save = f.save_request(&ready);
    save.preview_digest = "a".repeat(64);
    assert!(f
        .service
        .prepare_chat_export_save(&f.session, &save)
        .is_err());
    save = f.save_request(&ready);
    save.expected_preview_revision -= 1;
    assert!(f
        .service
        .prepare_chat_export_save(&f.session, &save)
        .is_err());
}

#[test]
fn save_intent_precedes_output_and_lost_reply_never_reissues_owner_or_final_effect() {
    let f = Fixture::new();
    f.append(1);
    let p = f
        .service
        .prepare_chat_export_preview(&f.session, &f.request())
        .unwrap();
    let ready = f.ready(&p.work.unwrap());
    let req = f.save_request(&ready);
    let saved = f
        .service
        .prepare_chat_export_save(&f.session, &req)
        .unwrap();
    let work = saved.work.unwrap();
    assert_eq!(
        saved.operation.state,
        ArchiveExportPhase::ChoosingDestination
    );
    assert!(f
        .service
        .lock_chat_export_effect(&f.session, &work)
        .is_err());
    assert!(f
        .service
        .prepare_chat_export_save(&f.session, &req)
        .unwrap()
        .work
        .is_none());
    f.service
        .select_chat_export_destination(
            &f.session,
            &work,
            "history.bundle",
            json!({"native":"fixture"}),
        )
        .unwrap();
    let chunk = f
        .service
        .read_chat_export_chunk(&f.session, &f.blobs, &work)
        .unwrap();
    assert!(chunk.final_chunk);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(chunk.rows[0].raw.as_ref().unwrap()).unwrap()
            ["authorization"],
        "[REDACTED]"
    );
    f.service
        .acknowledge_chat_export_chunk(
            &f.session,
            &work,
            chunk,
            ArchiveExportWriteProgress::default(),
        )
        .unwrap();
    let seal = ArchiveExportSaveSeal {
        preview_digest: req.preview_digest.clone(),
        manifest_sha256: "b".repeat(64),
        manifest_bytes: 10,
        part_count: 2,
        retained_blob_files: 1,
        written_bytes: 100,
        file_name: "history.bundle".into(),
    };
    let effects = std::cell::Cell::new(0);
    let result = f
        .service
        .seal_chat_export(&f.session, &work, seal.clone(), || {
            effects.set(effects.get() + 1);
            Ok(())
        })
        .unwrap();
    assert!(matches!(result.state, ArchiveExportPhase::Saved { .. }));
    assert!(f
        .service
        .seal_chat_export(&f.session, &work, seal, || {
            effects.set(effects.get() + 1);
            Ok(())
        })
        .is_err());
    assert_eq!(effects.get(), 1);
    let retry = f
        .service
        .prepare_chat_export_save(&f.session, &req)
        .unwrap();
    assert!(retry.work.is_none());
    assert!(matches!(
        retry.operation.state,
        ArchiveExportPhase::Saved { .. }
    ));
}

#[test]
fn deletion_blocks_pending_reads_writes_and_final_manifest_but_allows_metadata_stop() {
    let f = Fixture::new();
    let p = f
        .service
        .prepare_chat_export_preview(&f.session, &f.request())
        .unwrap();
    let ready = f.ready(&p.work.unwrap());
    let save = f
        .service
        .prepare_chat_export_save(&f.session, &f.save_request(&ready))
        .unwrap();
    let work = save.work.unwrap();
    f.service
        .select_chat_export_destination(
            &f.session,
            &work,
            "partial.bundle",
            json!({"native":"fixture"}),
        )
        .unwrap();
    let chunk = f
        .service
        .read_chat_export_chunk(&f.session, &f.blobs, &work)
        .unwrap();
    f.service
        .acknowledge_chat_export_chunk(
            &f.session,
            &work,
            chunk,
            ArchiveExportWriteProgress::default(),
        )
        .unwrap();
    f.deleting();
    assert!(f
        .service
        .lock_chat_export_effect(&f.session, &work)
        .is_err());
    assert!(f
        .service
        .read_chat_export_chunk(&f.session, &f.blobs, &work)
        .is_err());
    let selection = match ready.state {
        ArchiveExportPhase::Ready { seal } => seal,
        _ => panic!(),
    };
    let seal = ArchiveExportSaveSeal {
        preview_digest: selection.preview_digest,
        manifest_sha256: "b".repeat(64),
        manifest_bytes: 10,
        part_count: 0,
        retained_blob_files: 0,
        written_bytes: 10,
        file_name: "partial.bundle".into(),
    };
    let effects = std::cell::Cell::new(0);
    assert!(f
        .service
        .seal_chat_export(&f.session, &work, seal, || {
            effects.set(1);
            Ok(())
        })
        .is_err());
    assert_eq!(effects.get(), 0);
    let stopped = f
        .service
        .finish_chat_export_work(
            &f.session,
            &work,
            ArchiveExportEnd::Interrupted("Project lifecycle changed".into()),
            true,
            ArchiveExportWriteProgress::default(),
        )
        .unwrap();
    assert!(matches!(
        stopped.state,
        ArchiveExportPhase::Interrupted { partial: true, .. }
    ));
}

#[test]
fn live_discovery_reopens_original_operations_without_restoring_workers() {
    let mut f = Fixture::new();
    let original_request = f.request();
    let original = f
        .service
        .prepare_chat_export_preview(&f.session, &original_request)
        .unwrap();
    let mut ids = vec![original.operation.operation_id];
    for _ in 0..18 {
        let p = f
            .service
            .prepare_chat_export_preview(&f.session, &f.request())
            .unwrap();
        ids.push(p.operation.operation_id);
    }
    f.session = f.service.begin_execution_lifecycle().unwrap();
    let retry = f
        .service
        .prepare_chat_export_preview(&f.session, &original_request)
        .unwrap();
    assert!(retry.work.is_none());
    assert!(matches!(
        retry.operation.state,
        ArchiveExportPhase::Interrupted { partial: false, .. }
    ));
    let mut found = vec![];
    let mut after = None;
    let mut through = None;
    loop {
        let page = f
            .service
            .list_chat_exports(
                &f.session,
                &ArchiveExportListRequest {
                    project_id: f.project,
                    after_operation_id: after,
                    through_operation_id: through,
                    limit: 3,
                },
            )
            .unwrap();
        assert!(page.operations.len() <= 3);
        assert!(page.operations.iter().all(|op| matches!(
            op.state,
            ArchiveExportPhase::Interrupted { partial: false, .. }
        )));
        found.extend(page.operations.iter().map(|op| op.operation_id));
        after = page.next_operation_id;
        through = page.through_operation_id;
        if !page.has_more {
            break;
        }
    }
    ids.sort();
    assert_eq!(found, ids);
    assert!(f
        .service
        .inspect_chat_export(
            &f.session,
            &ArchiveExportInspectRequest {
                project_id: Uuid::new_v4(),
                operation_id: ids[0]
            }
        )
        .is_err());
    let page = f
        .service
        .list_chat_exports(
            &f.session,
            &ArchiveExportListRequest {
                project_id: Uuid::new_v4(),
                after_operation_id: None,
                through_operation_id: None,
                limit: 3,
            },
        )
        .unwrap();
    assert!(page.operations.is_empty());
}
