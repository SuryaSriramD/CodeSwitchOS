use super::*;
use codeswitch_orchestrator::{service::CoordinatorService, skills::*, Actor, Command, Operation};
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
    fn request(&self) -> SkillSaveRequest {
        SkillSaveRequest {
            save_request_id: Uuid::new_v4(),
            scope: self.scope.clone(),
            reference: self.reference.clone(),
            expected_registry_revision: self.revision,
        }
    }
    fn begin(&self, registry: &Arc<Registry>, request: &SkillSaveRequest) -> RunningOriginal {
        match registry
            .begin(
                &self.held,
                request,
                &Arc::new(std::sync::atomic::AtomicBool::new(false)),
            )
            .unwrap()
        {
            Begin::Original(value) => value,
            Begin::Observe(_) => panic!("fixture must be original"),
        }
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
fn actual_registry_chooser_completion_uses_exact_bytes_and_one_exclusive_file() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let request = f.request();
    let mut original = f.begin(&registry, &request);
    let expected = f
        .held
        .service
        .skills()
        .export(&f.held.session, &f.scope, &f.reference, &f.held.blobs)
        .unwrap()
        .content;
    let destination = f.destination();
    let view = original.finish(Ok(Some(destination.clone()))).unwrap();
    assert_eq!(view.receipt.unwrap().stage, SkillSaveStage::Saved);
    assert_eq!(fs::read_to_string(&destination).unwrap(), expected);
    assert!(matches!(
        registry
            .begin(
                &f.held,
                &request,
                &Arc::new(std::sync::atomic::AtomicBool::new(false))
            )
            .unwrap(),
        Begin::Observe(_)
    ));
    assert!(original
        .finish(Ok(Some(f.selected.join("replacement.json"))))
        .is_err());
    assert!(!f.selected.join("replacement.json").exists());
    assert!(registry.entries.lock().unwrap().is_empty());
}
#[test]
fn dropped_chooser_keeps_original_resources_and_duplicate_never_reopens() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let request = f.request();
    let original = f.begin(&registry, &request);
    drop(original);
    let view = registry.inspect(&f.held, &request).unwrap();
    assert_eq!(view.activity, Activity::RecoveryRequired);
    assert_eq!(view.receipt.unwrap().stage, SkillSaveStage::Prepared);
    assert!(matches!(
        registry
            .begin(
                &f.held,
                &request,
                &Arc::new(std::sync::atomic::AtomicBool::new(false))
            )
            .unwrap(),
        Begin::Observe(_)
    ));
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
    drop(registry);
    assert!(service.upgrade().is_none());
}
#[test]
fn concurrent_duplicate_requests_have_one_actual_chooser_owner() {
    let f = Arc::new(Fixture::new());
    let registry = Arc::new(Registry::default());
    let request = f.request();
    let start = Arc::new(std::sync::Barrier::new(2));
    let busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let threads = (0..2)
        .map(|_| {
            let f = Arc::clone(&f);
            let registry = Arc::clone(&registry);
            let request = request.clone();
            let start = Arc::clone(&start);
            let busy = Arc::clone(&busy);
            std::thread::spawn(move || {
                start.wait();
                registry.begin(&f.held, &request, &busy)
            })
        })
        .collect::<Vec<_>>();
    let results = threads
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        results
            .iter()
            .filter(|v| matches!(v, Ok(Begin::Original(_))))
            .count(),
        1
    );
    assert_eq!(registry.entries.lock().unwrap().len(), 1);
    assert!(!f.destination().exists());
}
#[test]
fn lost_output_response_recovers_receipt_after_body_deletion_without_rewrite() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let request = f.request();
    let mut original = f.begin(&registry, &request);
    let view = original.finish(Ok(Some(f.destination()))).unwrap();
    let saved = view.receipt.unwrap();
    drop(original); // caller loses reply
    fs::remove_file(
        f.selected
            .join("blobs")
            .join(format!("{}.blob", saved.content_hash)),
    )
    .unwrap();
    f.fence("deleted");
    let status = registry.inspect(&f.held, &request).unwrap();
    assert_eq!(status.receipt.unwrap(), saved);
    assert!(matches!(
        registry
            .begin(
                &f.held,
                &request,
                &Arc::new(std::sync::atomic::AtomicBool::new(false))
            )
            .unwrap(),
        Begin::Observe(_)
    ));
    assert_eq!(
        fs::metadata(f.destination()).unwrap().len(),
        saved.content_bytes
    );
}
#[test]
fn lifecycle_core_or_source_drift_after_intent_refuses_file_creation() {
    for kind in ["deleting", "core", "source"] {
        let f = Fixture::new();
        let registry = Arc::new(Registry::default());
        let request = f.request();
        let mut original = f.begin(&registry, &request);
        match kind {
            "core" => {
                f.held.service.begin_execution_lifecycle().unwrap();
            }
            "source" => {
                Fixture::import(&f.held, &f.scope, "later", 1);
            }
            _ => f.fence(kind),
        }
        assert!(original.finish(Ok(Some(f.destination()))).is_err());
        assert!(!f.destination().exists());
        drop(original);
        assert_eq!(registry.entries.lock().unwrap().len(), 1);
    }
}
#[test]
fn existing_file_is_not_overwritten_and_uncertain_owner_is_not_evicted() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let request = f.request();
    let mut original = f.begin(&registry, &request);
    fs::write(f.destination(), b"original user file").unwrap();
    let view = original.finish(Ok(Some(f.destination()))).unwrap();
    assert_eq!(
        view.receipt.unwrap().stage,
        SkillSaveStage::RecoveryRequired
    );
    assert_eq!(fs::read(f.destination()).unwrap(), b"original user file");
    drop(original);
    assert_eq!(registry.entries.lock().unwrap().len(), 1);
    assert!(
        registry
            .find(&request)
            .unwrap()
            .unwrap()
            .lock()
            .unwrap()
            .original
            .as_ref()
            .unwrap()
            .retained_bytes()
            < 256 * 1024
    );
}
#[test]
fn eight_uncertain_originals_bound_before_new_intent_but_completed_records_have_no_lifetime_cap() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    for _ in 0..16 {
        let request = f.request();
        let mut original = f.begin(&registry, &request);
        original.finish(Ok(None)).unwrap();
    }
    assert!(registry.entries.lock().unwrap().is_empty());
    for _ in 0..LIVE {
        let request = f.request();
        drop(f.begin(&registry, &request));
    }
    let request = f.request();
    assert!(registry
        .begin(
            &f.held,
            &request,
            &Arc::new(std::sync::atomic::AtomicBool::new(false))
        )
        .is_err());
    assert!(f
        .held
        .service
        .skill_save_status(&f.held.session, &request)
        .unwrap()
        .is_none());
    assert_eq!(registry.entries.lock().unwrap().len(), LIVE);
}
#[test]
fn new_registry_or_service_cannot_adopt_a_durable_prepared_original() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let request = f.request();
    drop(f.begin(&registry, &request));
    drop(registry);
    let restarted = Arc::new(Registry::default());
    assert!(matches!(
        restarted
            .begin(
                &f.held,
                &request,
                &Arc::new(std::sync::atomic::AtomicBool::new(false))
            )
            .unwrap(),
        Begin::Observe(_)
    ));
    assert!(restarted.entries.lock().unwrap().is_empty());
    assert!(!f.destination().exists());
}
#[test]
fn poisoned_actual_owner_keeps_receipt_and_custody_without_replacement() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let request = f.request();
    let original = f.begin(&registry, &request);
    let entry = Arc::clone(&original.entry);
    assert!(std::thread::spawn(move || {
        let _guard = entry.lock().unwrap();
        panic!("synthetic owner panic");
    })
    .join()
    .is_err());
    drop(original);
    let view = registry.inspect(&f.held, &request).unwrap();
    assert_eq!(view.activity, Activity::RecoveryRequired);
    assert!(view.receipt.is_none());
    assert_eq!(
        f.held
            .service
            .skill_save_status(&f.held.session, &request)
            .unwrap()
            .unwrap()
            .stage,
        SkillSaveStage::Prepared
    );
    assert!(matches!(
        registry
            .begin(
                &f.held,
                &request,
                &Arc::new(std::sync::atomic::AtomicBool::new(false))
            )
            .unwrap(),
        Begin::Observe(_)
    ));
}

#[test]
fn actual_post_write_failure_keeps_original_file_descriptors_and_never_rewrites() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let request = f.request();
    let mut original = f.begin(&registry, &request);
    crate::native_export_save::RetainedExportFile::fail_after_write();
    let view = original.finish(Ok(Some(f.destination()))).unwrap();
    let receipt = view.receipt.unwrap();
    assert_eq!(receipt.stage, SkillSaveStage::RecoveryRequired);
    assert_eq!(receipt.written_bytes, receipt.content_bytes);
    let bytes = fs::read(f.destination()).unwrap();
    drop(original);
    let slot = registry.find(&request).unwrap().unwrap();
    assert!(slot.lock().unwrap().target.is_some());
    assert!(matches!(
        registry
            .begin(
                &f.held,
                &request,
                &Arc::new(std::sync::atomic::AtomicBool::new(false))
            )
            .unwrap(),
        Begin::Observe(_)
    ));
    assert_eq!(fs::read(f.destination()).unwrap(), bytes);
}
#[test]
fn another_service_or_blob_allocation_cannot_inspect_or_prune_the_live_original() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let request = f.request();
    drop(f.begin(&registry, &request));
    let foreign_service = Held {
        service: Arc::new(CoordinatorService::new(
            Store::open(&f.database, &KEY).unwrap(),
        )),
        session: Arc::clone(&f.held.session),
        blobs: Arc::clone(&f.held.blobs),
        _app_lock: f.held._app_lock.try_clone().unwrap(),
    };
    assert!(registry.inspect(&foreign_service, &request).is_err());
    let foreign_blobs = Held {
        service: Arc::clone(&f.held.service),
        session: Arc::clone(&f.held.session),
        blobs: Arc::new(BlobStore::open(f.selected.join("blobs"), &KEY).unwrap()),
        _app_lock: f.held._app_lock.try_clone().unwrap(),
    };
    assert!(registry.inspect(&foreign_blobs, &request).is_err());
    assert_eq!(registry.entries.lock().unwrap().len(), 1);
}
#[test]
fn definite_read_only_preparation_error_does_not_consume_active_owner_capacity() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let mut request = f.request();
    request.expected_registry_revision = 99;
    assert!(registry
        .begin(
            &f.held,
            &request,
            &Arc::new(std::sync::atomic::AtomicBool::new(false))
        )
        .is_err());
    assert!(registry.entries.lock().unwrap().is_empty());
    assert!(f
        .held
        .service
        .skill_save_status(&f.held.session, &request)
        .unwrap()
        .is_none());
}

#[path = "skills_hub_save_activity_tests.rs"]
mod activity_tests;
