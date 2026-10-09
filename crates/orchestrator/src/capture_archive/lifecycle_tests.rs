use super::*;
use crate::{
    project_lifecycle::project_lifecycle_key, service::CoordinatorService, Actor, Command,
    Operation,
};
use codeswitch_storage::CommitInventory;
use std::fs;

const KEY: [u8; 32] = [73; 32];

struct Fixture {
    directory: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    project: Uuid,
    blobs: BlobStore,
    request: CaptureRequest,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap().join("source");
        git2::Repository::init(&root).unwrap();
        fs::write(root.join("file.txt"), b"original baseline\n").unwrap();
        let service =
            CoordinatorService::new(Store::open(directory.path().join("state.db"), &KEY).unwrap());
        let state = service
            .execute(Command {
                command_id: "project".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Capture lifecycle".into(),
                    root_path: root.to_str().unwrap().into(),
                },
            })
            .unwrap();
        let project = Uuid::parse_str(&state.project.unwrap().id).unwrap();
        let session = service.begin_execution_lifecycle().unwrap();
        let blobs = BlobStore::open(directory.path().join("blobs"), &KEY).unwrap();
        let request = CaptureRequest {
            command_id: "original-capture".into(),
            expected_project_id: project,
            expected_selection_revision: 0,
            selected_paths: vec!["file.txt".into()],
            limits: SnapshotLimits::default(),
        };
        Self {
            directory,
            service,
            session,
            project,
            blobs,
            request,
        }
    }
    fn fence(&self, state: &str) {
        let key = project_lifecycle_key(self.project);
        let revision = self
            .service
            .store
            .load_projection(&key)
            .unwrap()
            .map_or(0, |p| p.revision);
        self.service.store.commit_with_inventory(&key, revision, &Uuid::new_v4().to_string(),
            &serde_json::json!({"schema_version":1,"project_id":self.project,"generation":revision+1,"state":state}),
            &[], &[], &[], &CommitInventory::project(&self.project.to_string(), 0)).unwrap();
    }
    fn archive(&self) -> CaptureArchiveService<'_> {
        self.service.capture_archives()
    }
    fn prepare(&self) -> CapturePreparation<'_> {
        self.archive()
            .prepare(&self.session, &self.request)
            .unwrap()
    }
    fn blob_count(&self) -> usize {
        fs::read_dir(self.directory.path().join("blobs"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|s| s == "blob"))
            .count()
    }
    fn journal_value(&self) -> serde_json::Value {
        self.service
            .store
            .load_projection(&journal::key(capture_id(&self.request)))
            .unwrap()
            .unwrap()
            .value
    }
    fn assert_unpublished(&self) {
        assert!(self
            .archive()
            .record(capture_id(&self.request))
            .unwrap()
            .is_none());
        assert!(self.archive().selection(self.project).unwrap().is_none());
        assert!(!self
            .service
            .store
            .replay(&self.project.to_string(), 0, 4096)
            .unwrap()
            .iter()
            .any(|e| e.kind == "baselineCaptured"));
    }
}

#[test]
fn deleting_or_deleted_refuses_before_intent_or_blob_publication() {
    for state in ["deleting", "deleted"] {
        let f = Fixture::new();
        f.fence(state);
        assert!(f.archive().prepare(&f.session, &f.request).is_err());
        assert!(f
            .service
            .store
            .load_projection(&journal::key(capture_id(&f.request)))
            .unwrap()
            .is_none());
        assert_eq!(f.blob_count(), 0);
        f.assert_unpublished();
    }
}

#[test]
fn original_active_generation_change_prevents_capture_and_stage() {
    let f = Fixture::new();
    let preparation = f.prepare();
    let original = f.journal_value();
    f.fence("active");
    assert!(preparation.publish(&f.blobs).is_err());
    assert_eq!(f.journal_value(), original);
    assert_eq!(f.blob_count(), 0);
    f.assert_unpublished();
}

#[test]
fn deleting_after_manifest_retains_expected_chunks_without_publishing_any() {
    let f = Fixture::new();
    let result = f.prepare().publish_inner(&f.blobs, &mut |boundary| {
        if boundary == CapturePublicationBoundary::ManifestStaged {
            f.fence("deleting");
        }
    });
    assert!(result.is_err());
    assert_eq!(f.blob_count(), 0);
    let journal = f.journal_value();
    assert_eq!(journal["phase"]["state"], "publishing");
    assert!(!journal["phase"]["publication"]["capture"]["chunks"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(journal.get("lifecycle").is_some());
    f.assert_unpublished();
}

#[test]
fn deleting_between_bounded_chunks_keeps_only_original_partial_content() {
    let f = Fixture::new();
    fs::write(
        f.directory.path().join("source/file.txt"),
        vec![b'x'; CAPTURE_CHUNK_BYTES + 32],
    )
    .unwrap();
    let mut chunks = 0;
    let result = f.prepare().publish_inner(&f.blobs, &mut |boundary| {
        if let CapturePublicationBoundary::ChunkPublished(count) = boundary {
            chunks = count;
            if count == 1 {
                f.fence("deleting");
            }
        }
    });
    assert!(result.is_err());
    assert_eq!(chunks, 1);
    assert_eq!(f.blob_count(), 1);
    assert_eq!(
        f.journal_value()["phase"]["publication"]["capture"]["chunks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // The original request cannot recapture changed source or publish its missing chunk.
    assert!(f.archive().prepare(&f.session, &f.request).is_err());
    assert_eq!(f.blob_count(), 1);
    f.assert_unpublished();
}

#[test]
fn final_content_return_and_commit_both_require_original_lifecycle() {
    let f = Fixture::new();
    assert!(f
        .prepare()
        .publish_inner(&f.blobs, &mut |boundary| {
            if boundary == CapturePublicationBoundary::ArchiveAuthenticated {
                f.fence("deleting");
            }
        })
        .is_err());
    f.assert_unpublished();
    let f = Fixture::new();
    let published = f.prepare().publish(&f.blobs).unwrap();
    f.fence("deleting");
    assert!(f.archive().commit(&f.session, &published).is_err());
    f.assert_unpublished();
    assert_eq!(f.blob_count(), 1);
}

#[test]
fn completed_ack_recovers_after_deletion_and_content_loss_without_opening_blobs() {
    let f = Fixture::new();
    let published = f.prepare().publish(&f.blobs).unwrap();
    let receipt = f.archive().commit(&f.session, &published).unwrap();
    f.fence("deleted");
    for reference in &receipt.capture.chunks {
        fs::remove_file(
            f.directory
                .path()
                .join("blobs")
                .join(format!("{}.blob", reference.hash)),
        )
        .unwrap();
    }
    fs::remove_dir_all(f.directory.path().join("source")).unwrap();
    let recovered = f
        .archive()
        .recover_receipt(&f.session, &f.request)
        .unwrap()
        .unwrap();
    assert!(recovered.duplicate);
    assert_eq!(recovered.capture, receipt.capture);
    assert!(
        f.archive()
            .commit(&f.session, &published)
            .unwrap()
            .duplicate
    );
    let mut wrong = f.request.clone();
    wrong.selected_paths = vec!["different.txt".into()];
    assert!(f.archive().recover_receipt(&f.session, &wrong).is_err());
    let request = crate::capture_desktop::CaptureProjectBaselineRequest {
        command_id: f.request.command_id.clone(),
        expected_project_id: f.project,
        expected_selection_revision: 0,
        selected_paths: vec!["file.txt".into()],
    };
    assert!(f
        .service
        .recover_project_baseline(&f.session, &request)
        .unwrap()
        .is_some());
    assert_eq!(f.blob_count(), 0);
}

#[test]
fn resumed_manifest_uses_original_stage_recipe_after_core_restart() {
    let f = Fixture::new();
    let published = f.prepare().publish(&f.blobs).unwrap();
    let original = f.journal_value();
    drop(published);
    let current = f.service.begin_execution_lifecycle().unwrap();
    fs::remove_dir_all(f.directory.path().join("source")).unwrap();
    let resumed = f
        .archive()
        .prepare(&current, &f.request)
        .unwrap()
        .publish(&f.blobs)
        .unwrap();
    assert_eq!(f.journal_value(), original);
    assert!(!f.archive().commit(&current, &resumed).unwrap().duplicate);
}

#[test]
fn metadata_recovery_keeps_exact_live_core_and_dispatch_identity() {
    let f = Fixture::new();
    let published = f.prepare().publish(&f.blobs).unwrap();
    f.archive().commit(&f.session, &published).unwrap();
    let foreign = Fixture::new();
    let dispatch = foreign.service.store.dispatch_guard().unwrap();
    assert!(f
        .archive()
        .recover_receipt_with_dispatch(&dispatch, &f.session, &f.request)
        .is_err());
    drop(dispatch);
    let current = f.service.begin_execution_lifecycle().unwrap();
    assert!(f.archive().recover_receipt(&f.session, &f.request).is_err());
    assert!(
        f.archive()
            .recover_receipt(&current, &f.request)
            .unwrap()
            .unwrap()
            .duplicate
    );
}

#[test]
fn legacy_missing_binding_bytes_are_preserved_but_cannot_resume_publication() {
    let f = Fixture::new();
    let preparation = f.prepare();
    let mut journal = f
        .archive()
        .journal(&f.request, &digest(&f.request).unwrap())
        .unwrap()
        .unwrap();
    journal.lifecycle = None;
    let value = serde_json::to_value(&journal).unwrap();
    assert!(value.get("lifecycle").is_none());
    let decoded: journal::CaptureJournal = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), value);
    // An unbound live intent cannot pass the new native gate either. Historical records
    // keep their separate metadata reader; no legacy journal is retroactively attributed.
    let mut intent = preparation.intent;
    intent.lifecycle = None;
    let _dispatch = f.service.store.dispatch_guard().unwrap();
    assert!(f.archive().check_live_intent(&intent).is_err());

    let legacy = Fixture::new();
    let archive = legacy.archive();
    let (project, project_guard) = archive.project(legacy.project).unwrap();
    let id = capture_id(&legacy.request);
    let value = serde_json::json!({
        "revision":1,"captureId":id,"request":legacy.request,
        "requestDigest":digest(&legacy.request).unwrap(),"project":project,
        "projectGuard":project_guard,"phase":{"state":"preparing"}
    });
    let updates = [ProjectionUpdate {
        key: journal::INDEX_KEY.into(),
        expected_revision: 0,
        value: serde_json::json!({"revision":1,"captures":[id]}),
    }];
    let inventory = inventory::commit_inventory(&project, None, &updates, 0).unwrap();
    legacy
        .service
        .store
        .commit_with_inventory(
            &journal::key(id),
            0,
            &format!("capture-journal:{id}:intent"),
            &value,
            &[],
            &updates,
            &[project_guard, archive.core_guard(&legacy.session).unwrap()],
            &inventory,
        )
        .unwrap();
    assert!(archive.prepare(&legacy.session, &legacy.request).is_err());
    assert_eq!(
        legacy
            .service
            .store
            .load_command_projection(&journal::key(id), &format!("capture-journal:{id}:intent"))
            .unwrap(),
        Some(value)
    );
    let interrupted = legacy.journal_value();
    assert_eq!(interrupted["phase"]["state"], "interrupted");
    assert!(interrupted.get("lifecycle").is_none());
    assert_eq!(legacy.blob_count(), 0);
    assert!(archive.prepare(&legacy.session, &legacy.request).is_err());
    assert_eq!(legacy.journal_value(), interrupted);
}

#[test]
fn missing_stage_q_or_private_footprint_blocks_first_blob_even_with_intact_original() {
    for source in [
        "command_id",
        "json_extract(projection_json,'$.footprint.command')",
    ] {
        let f = Fixture::new();
        let original_command = format!("capture-journal:{}:stage", capture_id(&f.request));
        let result = f.prepare().publish_inner(&f.blobs, &mut |boundary| {
            if boundary != CapturePublicationBoundary::ManifestStaged { return; }
            let c = rusqlite::Connection::open(f.directory.path().join("state.db")).unwrap();
            c.pragma_update(None, "key", format!("x'{}'", "49".repeat(32))).unwrap();
            c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
            let query = format!("SELECT {source} FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1");
            let removed: String = c.query_row(&query, [&original_command], |row| row.get(0)).unwrap();
            assert_eq!(c.execute("DELETE FROM commands WHERE command_id=?1", [removed]).unwrap(), 1);
        });
        assert!(result.is_err());
        assert!(f
            .service
            .store
            .load_command_evidence(&journal::key(capture_id(&f.request)), &original_command)
            .unwrap()
            .is_some());
        assert_eq!(f.blob_count(), 0);
        f.assert_unpublished();
    }
}

#[test]
fn changed_expected_chunk_refuses_before_any_blob_write() {
    let f = Fixture::new();
    let published = f.prepare().publish(&f.blobs).unwrap();
    let before = f.blob_count();
    let gate = lifecycle::PublicationGate::new(
        &f.service.store,
        &published.preparation,
        &published.stored,
    );
    assert!(gate.put(&f.blobs, 0, b"different source").is_err());
    assert!(gate
        .put(&f.blobs, published.stored.capture.chunks.len(), b"extra")
        .is_err());
    assert_eq!(f.blob_count(), before);
}

#[test]
fn writer_failure_or_observer_unwind_never_retries_a_chunk() {
    let f = Fixture::new();
    let mut callback = |_| {};
    let mut writer = ChunkWriter::new(Some(&f.blobs), 1, &mut callback);
    assert!(writer.write_all(b"too many").is_err());
    assert!(writer.write_all(b"x").is_err());
    assert!(writer.flush().is_err());
    assert!(writer.finish().is_err());
    assert_eq!(f.blob_count(), 0);
    let mut calls = 0;
    let mut callback = |_| {
        calls += 1;
        panic!("lost observer reply");
    };
    let mut writer = ChunkWriter::new(
        Some(&f.blobs),
        (CAPTURE_CHUNK_BYTES * 2) as u64,
        &mut callback,
    );
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || writer.write_all(&vec![b'x'; CAPTURE_CHUNK_BYTES])
    ))
    .is_err());
    assert!(writer.write_all(b"later").is_err());
    assert!(writer.flush().is_err());
    assert!(writer.finish().is_err());
    assert_eq!(calls, 1);
    assert_eq!(f.blob_count(), 1);
}
