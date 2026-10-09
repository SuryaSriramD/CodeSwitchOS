//! Fixed save consumer with real native Store work and disposable exclusive
//! output; chooser injection is private and never constructs output authority.
use super::*;
use crate::native_activity::resources::tests::Fixture;
use codeswitch_orchestrator::{Actor, Command, Operation};
use std::{cell::Cell, fs};
struct SaveFixture {
    _native: Fixture,
    directory: tempfile::TempDir,
    c: Context,
    work: ArchiveExportWork,
    project: Uuid,
}
impl SaveFixture {
    fn new() -> Self {
        let native = Fixture::new();
        let directory = tempfile::tempdir().unwrap();
        let c = Context {
            service: Arc::clone(&native.service),
            session: Arc::clone(&native.session),
            blobs: Arc::clone(&native.blobs),
            _application_lock: Arc::new(native.lease.try_clone().unwrap()),
        };
        let project = c
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Retained output fixture".into(),
                    root_path: directory
                        .path()
                        .canonicalize()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                },
            })
            .unwrap()
            .project
            .unwrap()
            .id
            .parse()
            .unwrap();
        let preview = c
            .service
            .prepare_chat_export_preview(
                &c.session,
                &ArchiveExportPreviewRequest {
                    request_id: Uuid::new_v4(),
                    expected_revision: 0,
                    project_id: project,
                    expected_lifecycle_generation: 0,
                },
            )
            .unwrap()
            .work
            .unwrap();
        run_preview(&c, &preview).unwrap();
        let ready = c
            .service
            .inspect_chat_export(
                &c.session,
                &ArchiveExportInspectRequest {
                    project_id: project,
                    operation_id: preview.operation_id(),
                },
            )
            .unwrap()
            .unwrap();
        let ArchiveExportPhase::Ready { seal } = ready.state else {
            panic!("preview missing");
        };
        let work = c
            .service
            .prepare_chat_export_save(
                &c.session,
                &ArchiveExportSaveRequest {
                    request_id: Uuid::new_v4(),
                    expected_revision: 0,
                    project_id: project,
                    expected_lifecycle_generation: 0,
                    preview_operation_id: ready.operation_id,
                    expected_preview_revision: ready.control_revision,
                    preview_digest: seal.preview_digest,
                },
            )
            .unwrap()
            .work
            .unwrap();
        Self {
            _native: native,
            directory,
            c,
            work,
            project,
        }
    }
    fn status(&self) -> ArchiveExportOperation {
        self.c
            .service
            .inspect_chat_export(
                &self.c.session,
                &ArchiveExportInspectRequest {
                    project_id: self.project,
                    operation_id: self.work.operation_id(),
                },
            )
            .unwrap()
            .unwrap()
    }
    fn path(&self) -> std::path::PathBuf {
        self.directory
            .path()
            .canonicalize()
            .unwrap()
            .join("original.tar")
    }
}
#[test]
fn actual_save_retains_output_and_duplicate_native_receipt_cannot_reopen_chooser() {
    let f = SaveFixture::new();
    let path = f.path();
    let mut slot = writer::RetainedOutput::default();
    let chosen = Cell::new(0);
    run_save_with_destination(
        &f.c,
        &f.work,
        &mut slot,
        || Ok(()),
        |_| {
            chosen.set(chosen.get() + 1);
            Ok(Some(path.clone()))
        },
    );
    let saved = f.status();
    assert!(matches!(saved.state, ArchiveExportPhase::Saved { .. }));
    assert_eq!(chosen.get(), 1);
    assert!(slot.observation().1);
    let bytes = fs::read(&path).unwrap();
    assert_eq!(slot.progress().written_bytes, bytes.len() as u64);
    run_save_with_destination(
        &f.c,
        &f.work,
        &mut slot,
        || Ok(()),
        |_| {
            chosen.set(chosen.get() + 1);
            Ok(Some(path.clone()))
        },
    );
    assert_eq!(chosen.get(), 1);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(
        serde_json::to_value(f.status()).unwrap(),
        serde_json::to_value(saved).unwrap()
    );
}
#[test]
fn stopped_fixed_save_preserves_original_created_fd_and_partial_result_without_replay() {
    let f = SaveFixture::new();
    let path = f.path();
    let mut slot = writer::RetainedOutput::default();
    let chosen = Cell::new(0);
    run_save_with_destination(
        &f.c,
        &f.work,
        &mut slot,
        || {
            if path.exists() {
                Err("original negative control after creation".into())
            } else {
                Ok(())
            }
        },
        |_| {
            chosen.set(chosen.get() + 1);
            Ok(Some(path.clone()))
        },
    );
    let saved = f.status();
    assert!(matches!(
        saved.state,
        ArchiveExportPhase::Failed { partial: true, .. }
    ));
    assert_eq!(slot.observation(), (true, true, 0));
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    run_save_with_destination(
        &f.c,
        &f.work,
        &mut slot,
        || Ok(()),
        |_| {
            chosen.set(chosen.get() + 1);
            Ok(Some(path.clone()))
        },
    );
    assert_eq!(chosen.get(), 1);
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    assert_eq!(
        serde_json::to_value(f.status()).unwrap(),
        serde_json::to_value(saved).unwrap()
    );
}

#[test]
fn lost_destination_ack_preserves_exact_ancestor_without_creating_or_adopting_output() {
    let f = SaveFixture::new();
    let path = f.path();
    let mut slot = writer::RetainedOutput::default();
    let chosen = Cell::new(0);
    let selected = Cell::new(0);
    run_save_with_selection(
        &f.c,
        &f.work,
        &mut slot,
        || Ok(()),
        |_| {
            chosen.set(chosen.get() + 1);
            Ok(Some(path.clone()))
        },
        |destination| {
            selected.set(selected.get() + 1);
            f.c.service
                .select_chat_export_destination(
                    &f.c.session,
                    &f.work,
                    destination.name(),
                    destination.audit(),
                )
                .unwrap();
            Err("lost original destination acknowledgement".into())
        },
    );
    assert_eq!(slot.observation(), (true, false, 0));
    assert_eq!(slot.destination().unwrap().name(), "original.tar");
    assert_eq!(
        slot.destination().unwrap().audit()["parentPath"],
        f.directory
            .path()
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .as_ref()
    );
    assert!(!path.exists());
    let original = f.status();
    run_save_with_destination(
        &f.c,
        &f.work,
        &mut slot,
        || Ok(()),
        |_| {
            chosen.set(chosen.get() + 1);
            Ok(Some(path.clone()))
        },
    );
    assert_eq!((chosen.get(), selected.get()), (1, 1));
    assert!(!path.exists());
    assert_eq!(
        serde_json::to_value(f.status()).unwrap(),
        serde_json::to_value(original).unwrap()
    );
    assert_eq!(slot.observation(), (true, false, 0));
}
