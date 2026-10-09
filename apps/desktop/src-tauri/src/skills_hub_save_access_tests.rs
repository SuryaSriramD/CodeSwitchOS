//! Actual native save consumer after the chooser boundary, using disposable files.
use super::*;
use codeswitch_orchestrator::{
    execution::CoreSession, service::CoordinatorService, skills::*, Actor, Command, Operation,
};
use codeswitch_storage::{BackupError, BlobStore, CommitInventory, RetainedApplicationLock, Store};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};
const KEY: [u8; 32] = [47; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    held: Held,
    base: PathBuf,
    selected: PathBuf,
    database: PathBuf,
    scope: SkillScope,
    reference: SkillVersionRef,
    revision: u64,
}
fn directory(path: &Path) -> PathBuf {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    path.canonicalize().unwrap()
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = directory(&dir.path().join("base"));
        let selected = directory(&base.join("selected"));
        let owners = crate::application_lock::ApplicationOwnership {
            base: RetainedApplicationLock::acquire(&base).unwrap(),
            selected: Some(RetainedApplicationLock::acquire(&selected).unwrap()),
        };
        let database = selected.join("skills.db");
        let service = Arc::new(CoordinatorService::new(
            Store::open(&database, &KEY).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let result = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Save source".into(),
                    root_path: selected.to_str().unwrap().into(),
                },
            })
            .unwrap();
        let scope = SkillScope {
            expected_project_id: Uuid::parse_str(&result.project.unwrap().id).unwrap(),
            expected_project_revision: result.revision,
        };
        let blobs = Arc::new(BlobStore::open(selected.join("blobs"), &KEY).unwrap());
        let held = Held {
            service,
            session,
            blobs,
            _app_lock: owners.lease().unwrap(),
        };
        drop(owners);
        let reference = Self::import(&held, &scope, "first", 0);
        Self {
            _dir: dir,
            held,
            base,
            selected,
            database,
            scope,
            reference,
            revision: 1,
        }
    }
    fn import(held: &Held, scope: &SkillScope, name: &str, revision: u64) -> SkillVersionRef {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "format":"codeswitchos.skill.v1",
            "sidecar":{"namespace":"local","name":name,"version":"1","origin":"Local fixture","license":"MIT","entrypoints":["SKILL.md"],"dependencies":[],"declaredPermissions":[],"nativeOnly":null,"overlayBase":null},
            "files":[{"path":"SKILL.md","class":"instruction","mode":420,"dataBase64":"cmV2aWV3"}]
        })).unwrap();
        let preview = held
            .service
            .skills()
            .preview_import(&held.session, scope, &bytes)
            .unwrap();
        let view = preview.view();
        let request = SkillImportRequest {
            command_id: Uuid::new_v4(),
            scope: scope.clone(),
            expected_registry_revision: revision,
            preview_id: view.preview_id,
            input_hash: view.input_hash,
            reference: view.reference.clone(),
        };
        held.service
            .skills()
            .commit_import(&held.session, &request, Some(&preview), &held.blobs)
            .unwrap();
        view.reference
    }
    fn prepare(&self) -> RetainedSkillSave {
        RetainedSkillSave::prepare(&self.held, &self.scope, self.revision, &self.reference).unwrap()
    }
    fn fence(&self, state: &str) {
        let store = Store::open(&self.database, &KEY).unwrap();
        let key = codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(
            self.scope.expected_project_id,
        );
        let revision = store
            .load_projection(&key)
            .unwrap()
            .map_or(0, |p| p.revision);
        store.commit_with_inventory(&key, revision, &Uuid::new_v4().to_string(),
            &serde_json::json!({"schema_version":1,"project_id":self.scope.expected_project_id,"generation":revision+1,"state":state}),
            &[], &[], &[], &CommitInventory::project(&self.scope.expected_project_id.to_string(), 0)).unwrap();
    }
    fn destination(&self) -> PathBuf {
        self.selected.join("saved.codeswitchos.json")
    }
}
#[test]
fn deletion_or_generation_change_during_chooser_refuses_actual_save_without_new_file() {
    for state in ["deleting", "deleted", "active"] {
        let f = Fixture::new();
        let original = f.prepare();
        let destination = f.destination();
        f.fence(state);
        assert!(original.write(&destination).is_err());
        assert!(!destination.exists());
    }
}
#[test]
fn scope_or_original_source_drift_during_chooser_does_not_save_stale_bytes() {
    for kind in ["registry", "body", "core"] {
        let f = Fixture::new();
        let original = f.prepare();
        let destination = f.destination();
        match kind {
            "registry" => {
                Fixture::import(&f.held, &f.scope, "later", 1);
            }
            "body" => fs::remove_file(
                f.selected
                    .join("blobs")
                    .join(format!("{}.blob", original.prepared.view().content_hash)),
            )
            .unwrap(),
            "core" => {
                f.held.service.begin_execution_lifecycle().unwrap();
            }
            _ => unreachable!(),
        }
        assert!(original.write(&destination).is_err());
        assert!(!destination.exists());
    }
}
#[test]
fn unchanged_original_uses_existing_exclusive_writer_with_exact_bytes() {
    let f = Fixture::new();
    let original = f.prepare();
    let expected = original.prepared.view().content.clone();
    let destination = f.destination();
    assert_eq!(
        original.write(&destination).unwrap(),
        "saved.codeswitchos.json"
    );
    assert_eq!(fs::read_to_string(&destination).unwrap(), expected);
    let retry = f.prepare();
    assert!(retry.write(&destination).is_err());
    assert_eq!(fs::read_to_string(&destination).unwrap(), expected);
}
#[test]
fn chooser_owner_keeps_both_original_leases_when_runtime_owners_disappear() {
    let f = Fixture::new();
    let original = f.prepare();
    let destination = f.destination();
    let service = Arc::downgrade(&f.held.service);
    drop(f.held);
    assert!(service.upgrade().is_some());
    assert!(matches!(
        RetainedApplicationLock::acquire(&f.base),
        Err(BackupError::Busy)
    ));
    assert!(matches!(
        RetainedApplicationLock::acquire(&f.selected),
        Err(BackupError::Busy)
    ));
    original.write(&destination).unwrap();
    assert!(service.upgrade().is_none());
    let _base = RetainedApplicationLock::acquire(&f.base).unwrap();
    let _selected = RetainedApplicationLock::acquire(&f.selected).unwrap();
}
