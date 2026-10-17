use super::*;
#[cfg(test)]
use crate::projects::ProjectSelectionFixture as _;
use codeswitch_orchestrator::{
    service::{
        projects::{OpenProjectRequest, ProjectOpenOperation},
        CoordinatorService,
    },
    skills::{SkillFileClass, SkillImportRequest},
    Actor, Command, Operation,
};
use codeswitch_storage::{BlobStore, Store};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

struct Fixture {
    dir: tempfile::TempDir,
    held: Held,
    scope: SkillScope,
    broker: SkillsBroker,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(dir.path().join("skills.db"), &[53; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Directory fixture".into(),
                    root_path: dir.path().to_str().unwrap().into(),
                },
            })
            .unwrap();
        let scope = SkillScope {
            expected_project_id: Uuid::parse_str(&state.project.unwrap().id).unwrap(),
            expected_project_revision: state.revision,
        };
        let blobs = Arc::new(BlobStore::open(dir.path().join("blobs"), &[53; 32]).unwrap());
        let held = Held {
            service,
            session,
            blobs,
            _app_lock: fs::File::create(dir.path().join("fixture-lock"))
                .unwrap()
                .into(),
        };
        tree(&dir.path().join("source"));
        Self {
            dir,
            held,
            scope,
            broker: SkillsBroker::default(),
        }
    }
    fn choose(&self) -> SkillDirectorySelection {
        finish_choice(
            &self.held,
            &self.broker,
            &self.scope,
            Some(self.dir.path().join("source").canonicalize().unwrap()),
        )
        .unwrap()
        .unwrap()
    }
    fn declarations(&self, v: &SkillDirectorySelection) -> PreviewSkillDirectoryRequest {
        PreviewSkillDirectoryRequest {
            scope: self.scope.clone(),
            capture_id: v.capture_id,
            capture_digest: v.capture_digest.clone(),
            sidecar: sidecar(),
            classes: v
                .files
                .iter()
                .map(|f| SkillDirectoryClass {
                    path: f.path.clone(),
                    class: f.class,
                })
                .collect(),
        }
    }
    fn import_request(&self, v: &SkillPreview) -> SkillImportRequest {
        SkillImportRequest {
            command_id: Uuid::new_v4(),
            scope: self.scope.clone(),
            expected_registry_revision: 0,
            preview_id: v.preview_id,
            input_hash: v.input_hash.clone(),
            reference: v.reference.clone(),
        }
    }
}
fn tree(root: &Path) {
    for (name, bytes, mode) in [
        (
            "SKILL.md",
            b"# Example\nUse the selected project.".as_slice(),
            0o640,
        ),
        ("scripts/run.sh", b"exit 0\n".as_slice(), 0o750),
        (
            "references/caf\u{e9}-\u{96ea}.md",
            b"Reference bytes".as_slice(),
            0o600,
        ),
        ("assets/image.bin", b"\x00\x01\xff".as_slice(), 0o644),
        (
            "agents/provider.yaml",
            b"display_name: Example\n".as_slice(),
            0o644,
        ),
        (".hidden", b"preserved".as_slice(), 0o400),
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }
}
fn sidecar() -> SkillSidecar {
    SkillSidecar {
        namespace: "fixture".into(),
        name: "directory".into(),
        version: "1".into(),
        origin: "Explicit synthetic directory".into(),
        license: "MIT".into(),
        entrypoints: vec!["SKILL.md".into()],
        dependencies: vec![],
        declared_permissions: vec![],
        native_only: None,
        overlay_base: None,
    }
}

#[test]
fn directory_choice_and_preview_retain_exact_files_without_reopening_source() {
    let f = Fixture::new();
    let selected = f.choose();
    fs::remove_dir_all(f.dir.path().join("source")).unwrap();
    let p = preview(&f.held, &f.broker, f.declarations(&selected)).unwrap();
    assert_eq!(p.files, selected.files);
    assert_eq!(p.raw_bytes, selected.raw_bytes);
    assert!(p.quarantine);
    assert!(!p.effective_enabled);
    assert!(!p.execution_available);
    assert_eq!(p.files.len(), 6);
    assert_eq!(
        p.files
            .iter()
            .find(|v| v.path == "scripts/run.sh")
            .unwrap()
            .mode,
        0o750
    );
}

#[test]
fn cancelled_choice_preserves_original_capture_and_prepared_preview() {
    let f = Fixture::new();
    let a = f.choose();
    let p = preview(&f.held, &f.broker, f.declarations(&a)).unwrap();
    assert!(finish_choice(&f.held, &f.broker, &f.scope, None)
        .unwrap()
        .is_none());
    assert_eq!(f.broker.directory.lock().unwrap().as_ref().unwrap().view, a);
    assert_eq!(
        f.broker
            .cache
            .lock()
            .unwrap()
            .entry
            .as_ref()
            .unwrap()
            .prepared
            .view(),
        p
    );
}

#[test]
fn directory_preview_rejects_changed_capture_project_and_core_bindings() {
    let f = Fixture::new();
    let a = f.choose();
    for field in 0..4 {
        let mut r = f.declarations(&a);
        match field {
            0 => r.capture_id = Uuid::new_v4(),
            1 => r.capture_digest = "0".repeat(64),
            2 => r.scope.expected_project_id = Uuid::new_v4(),
            _ => r.scope.expected_project_revision += 1,
        }
        assert!(preview(&f.held, &f.broker, r).is_err());
    }
    let next = f.held.service.begin_execution_lifecycle().unwrap();
    let h = Held {
        service: Arc::clone(&f.held.service),
        session: Arc::new(next),
        blobs: Arc::clone(&f.held.blobs),
        _app_lock: f.held._app_lock.try_clone().unwrap(),
    };
    assert!(preview(&h, &f.broker, f.declarations(&a)).is_err());
}

#[test]
fn navigation_before_capture_and_after_capture_rejects_old_selection() {
    let f = Fixture::new();
    let a = f.choose();
    fs::create_dir(f.dir.path().join("second")).unwrap();
    let catalog = f.held.service.project_catalog(&f.held.session).unwrap();
    f.held
        .service
        .open_project_fixture(
            &f.held.session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: "Another project".into(),
                    root_path: f.dir.path().join("second").to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    assert!(finish_choice(
        &f.held,
        &f.broker,
        &f.scope,
        Some(f.dir.path().join("source").canonicalize().unwrap())
    )
    .is_err());
    assert!(preview(&f.held, &f.broker, f.declarations(&a)).is_err());
    assert!(retain(
        &f.held,
        &f.broker,
        &f.scope,
        capture_skill_directory(&f.dir.path().join("source").canonicalize().unwrap()).unwrap()
    )
    .is_err());
}

#[test]
fn missing_or_replaced_directory_handle_cannot_supply_a_preview() {
    let f = Fixture::new();
    let a = f.choose();
    let r = f.declarations(&a);
    let b = f.choose();
    assert_ne!(a.capture_id, b.capture_id);
    assert!(preview(&f.held, &f.broker, r.clone()).is_err());
    *f.broker.directory.lock().unwrap() = None;
    assert!(preview(&f.held, &f.broker, r).is_err());
}

#[test]
fn every_original_file_needs_one_class_and_declarations_change_bundle_identity() {
    let f = Fixture::new();
    let a = f.choose();
    let r = f.declarations(&a);
    let p = preview(&f.held, &f.broker, r.clone()).unwrap();
    for mutation in 0..3 {
        let mut bad = r.clone();
        match mutation {
            0 => {
                bad.classes.pop();
            }
            1 => bad.classes.push(bad.classes[0].clone()),
            _ => bad.classes[0].path = "extra.md".into(),
        }
        assert!(preview(&f.held, &f.broker, bad).is_err());
    }
    let mut changed = r.clone();
    changed.sidecar.version = "2".into();
    let q = preview(&f.held, &f.broker, changed).unwrap();
    assert_ne!(p.reference.bundle_hash, q.reference.bundle_hash);
    let mut changed = r;
    changed
        .classes
        .iter_mut()
        .find(|v| v.path == ".hidden")
        .unwrap()
        .class = SkillFileClass::Asset;
    let q = preview(&f.held, &f.broker, changed).unwrap();
    assert_ne!(p.reference.bundle_hash, q.reference.bundle_hash);
    assert_eq!(
        f.broker
            .directory
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .view
            .capture_digest,
        a.capture_digest
    );
}

#[test]
fn unresolved_original_import_blocks_directory_replacement_until_receipt_recovery() {
    let f = Fixture::new();
    let a = f.choose();
    let p = preview(&f.held, &f.broker, f.declarations(&a)).unwrap();
    let request = f.import_request(&p);
    f.broker.cache.lock().unwrap().original(&request).unwrap();
    assert!(replaceable(&f.broker).is_err());
    assert!(preview(&f.held, &f.broker, f.declarations(&a)).is_err());
    assert!(finish_choice(
        &f.held,
        &f.broker,
        &f.scope,
        Some(f.dir.path().join("source").canonicalize().unwrap())
    )
    .is_err());
    let receipt = {
        let mut c = f.broker.cache.lock().unwrap();
        f.held
            .service
            .skills()
            .commit_import(
                &f.held.session,
                &request,
                c.original(&request).unwrap(),
                &f.held.blobs,
            )
            .unwrap()
    };
    assert!(!receipt.duplicate);
    let ack = f
        .held
        .service
        .skills()
        .commit_import(&f.held.session, &request, None, &f.held.blobs)
        .unwrap();
    assert!(ack.duplicate);
    assert_eq!(receipt.source, ack.source);
    f.broker.cache.lock().unwrap().outcome(&request, true);
    assert!(replaceable(&f.broker).is_ok());
}

#[test]
fn directory_request_rejects_paths_unknown_fields_and_oversized_declarations() {
    let f = Fixture::new();
    let a = f.choose();
    let r = f.declarations(&a);
    let mut json = serde_json::to_value(&r).unwrap();
    json["path"] = "/arbitrary/path".into();
    assert!(serde_json::from_value::<PreviewSkillDirectoryRequest>(json).is_err());
    assert!(serde_json::from_value::<ChooseSkillDirectoryRequest>(
        serde_json::json!({"scope":f.scope,"path":"/tmp"})
    )
    .is_err());
    let mut bad = r.clone();
    bad.sidecar.origin = "\n".repeat(16 * 1024);
    assert!(preview(&f.held, &f.broker, bad).is_err());
    let mut bad = r;
    bad.classes = vec![bad.classes[0].clone(); 1025];
    assert!(preview(&f.held, &f.broker, bad).is_err());
}

#[test]
fn actual_directory_wire_import_export_and_portable_reimport_preserve_identity() {
    let f = Fixture::new();
    let selection = f.choose();
    let request = f.declarations(&selection);
    let view = preview(&f.held, &f.broker, request.clone()).unwrap();
    let import_request = f.import_request(&view);
    let receipt = {
        let mut c = f.broker.cache.lock().unwrap();
        f.held
            .service
            .skills()
            .commit_import(
                &f.held.session,
                &import_request,
                c.original(&import_request).unwrap(),
                &f.held.blobs,
            )
            .unwrap()
    };
    let exported = f
        .held
        .service
        .skills()
        .export(&f.held.session, &f.scope, &view.reference, &f.held.blobs)
        .unwrap();
    let restored = f
        .held
        .service
        .skills()
        .preview_import(&f.held.session, &f.scope, exported.content.as_bytes())
        .unwrap();
    assert_eq!(restored.view().reference, view.reference);
    assert_eq!(restored.view().files, view.files);
    let json = serde_json::json!({"scope":f.scope,"selection":selection,"previewRequest":request,
        "preview":view,"importRequest":import_request,"receipt":receipt,"export":exported});
    let output = serde_json::to_string_pretty(&json).unwrap();
    assert!(!output.contains(f.dir.path().to_str().unwrap()));
    if let Some(path) = std::env::var_os("CODESWITCH_SKILL_DIRECTORY_WIRE_OUTPUT") {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        file.write_all(format!("{output}\n").as_bytes()).unwrap();
    }
}
