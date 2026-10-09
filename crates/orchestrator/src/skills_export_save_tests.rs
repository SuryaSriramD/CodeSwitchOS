use super::*;
use crate::{Actor, Command, Operation};
use codeswitch_storage::CommitInventory;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
const KEY: [u8; 32] = [117; 32];
struct Fixture {
    dir: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    request: SkillSaveRequest,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(dir.path().join("skills.db"), &KEY).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let project = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Save".into(),
                    root_path: dir.path().to_str().unwrap().into(),
                },
            })
            .unwrap();
        let scope = SkillScope {
            expected_project_id: Uuid::parse_str(&project.project.unwrap().id).unwrap(),
            expected_project_revision: project.revision,
        };
        let blobs = Arc::new(BlobStore::open(dir.path().join("blobs"), &KEY).unwrap());
        let reference = import(&service, &session, &blobs, &scope, "first", 0);
        Self {
            dir,
            service,
            session,
            blobs,
            request: SkillSaveRequest {
                save_request_id: Uuid::new_v4(),
                scope,
                reference,
                expected_registry_revision: 1,
            },
        }
    }
    fn owner(&self) -> Box<OriginalSkillSave> {
        match self
            .service
            .prepare_skill_save(&self.session, &self.request, &self.blobs)
            .unwrap()
        {
            SkillSavePreparation::Original(owner) => owner,
            SkillSavePreparation::Historical(_) => panic!("fixture must be fresh"),
        }
    }
    fn status(&self) -> SkillSaveStatus {
        self.service
            .skill_save_status(&self.session, &self.request)
            .unwrap()
            .unwrap()
    }
    fn connection(&self) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(self.dir.path().join("skills.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "75".repeat(32)))
            .unwrap();
        c
    }
    fn fence(&self, state: &str) {
        self.service.store.commit_with_inventory(&crate::project_lifecycle::project_lifecycle_key(self.request.scope.expected_project_id), 0,
            &Uuid::new_v4().to_string(), &serde_json::json!({"schema_version":1,"project_id":self.request.scope.expected_project_id,"generation":1,"state":state}),
            &[], &[], &[], &CommitInventory::project(&self.request.scope.expected_project_id.to_string(),0)).unwrap();
    }
    fn remove_body(&self, owner: &OriginalSkillSave) {
        let reference = &owner.intent.blob;
        // BlobStore's public path is an observation only in this disposable
        // corruption fixture; removing content never removes the protected ACK.
        let path = blob_path(self.dir.path().join("blobs"), &reference.hash);
        std::fs::remove_file(path).unwrap();
    }
}
fn blob_path(root: PathBuf, hash: &str) -> PathBuf {
    root.join(format!("{hash}.blob"))
}
fn import(
    service: &CoordinatorService,
    session: &CoreSession,
    blobs: &BlobStore,
    scope: &SkillScope,
    name: &str,
    revision: u64,
) -> SkillVersionRef {
    let bytes = serde_json::to_vec(&serde_json::json!({"format":"codeswitchos.skill.v1","sidecar":{"namespace":"local","name":name,"version":"1","origin":"fixture","license":"MIT","entrypoints":["SKILL.md"],"dependencies":[],"declaredPermissions":[],"nativeOnly":null,"overlayBase":null},"files":[{"path":"SKILL.md","class":"instruction","mode":420,"dataBase64":"cmV2aWV3"}]})).unwrap();
    let original = service
        .skills()
        .preview_import(session, scope, &bytes)
        .unwrap();
    let view = original.view();
    service
        .skills()
        .commit_import(
            session,
            &SkillImportRequest {
                command_id: Uuid::new_v4(),
                scope: scope.clone(),
                expected_registry_revision: revision,
                preview_id: view.preview_id,
                input_hash: view.input_hash,
                reference: view.reference.clone(),
            },
            Some(&original),
            blobs,
        )
        .unwrap();
    view.reference
}
fn success(export: &SkillExport) -> SkillSaveFileResult {
    SkillSaveFileResult {
        verified: true,
        written_bytes: export.content.len() as u64,
    }
}
#[test]
fn actual_fixed_intent_precedes_writer_and_terminal_drops_body() {
    let f = Fixture::new();
    let mut owner = f.owner();
    assert!(f
        .service
        .skill_save_status(&f.session, &f.request)
        .unwrap()
        .is_none());
    owner.retain_intent().unwrap();
    assert_eq!(f.status().stage, SkillSaveStage::Prepared);
    let calls = AtomicUsize::new(0);
    let saved = owner
        .write_once("bundle.json", |export| {
            calls.fetch_add(1, Ordering::SeqCst);
            success(export)
        })
        .unwrap();
    assert_eq!(saved.stage, SkillSaveStage::Saved);
    assert_eq!(saved.receipt_revision, 3);
    assert!(owner.prepared.is_none());
    assert!(owner.write_once("other.json", success).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(f.status(), saved);
}
#[test]
fn every_lost_ack_preserves_original_and_never_reexecutes_writer() {
    for revision in 1..=3 {
        let f = Fixture::new();
        let mut owner = f.owner();
        let calls = AtomicUsize::new(0);
        journal::LOST_REVISION.set(revision);
        if revision == 1 {
            assert!(owner.retain_intent().is_err());
        } else {
            owner.retain_intent().unwrap();
            assert!(owner
                .write_once("bundle.json", |e| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    success(e)
                })
                .is_err());
        }
        assert!(owner.retain_intent().is_err());
        assert!(owner.write_once("again.json", success).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), usize::from(revision == 3));
        let saved = f.status();
        assert_eq!(saved.receipt_revision, revision);
        assert!(matches!(
            f.service
                .prepare_skill_save(&f.session, &f.request, &f.blobs)
                .unwrap(),
            SkillSavePreparation::Historical(_)
        ));
    }
}
#[test]
fn lost_final_reply_recovers_without_body_and_after_deletion() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    journal::LOST_REVISION.set(3);
    assert!(owner.write_once("bundle.json", success).is_err());
    f.remove_body(&owner);
    f.fence("deleted");
    let saved = f.status();
    assert_eq!(saved.stage, SkillSaveStage::Saved);
    assert!(matches!(
        f.service
            .prepare_skill_save(&f.session, &f.request, &f.blobs)
            .unwrap(),
        SkillSavePreparation::Historical(_)
    ));
    assert!(owner.write_once("replacement.json", success).is_err());
}
#[test]
fn source_core_and_lifecycle_drift_refuse_before_any_file_callback() {
    for kind in ["source", "core", "deleting", "deleted"] {
        let f = Fixture::new();
        let mut owner = f.owner();
        owner.retain_intent().unwrap();
        match kind {
            "source" => {
                import(
                    &f.service,
                    &f.session,
                    &f.blobs,
                    &f.request.scope,
                    "second",
                    1,
                );
            }
            "core" => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            _ => f.fence(kind),
        }
        let calls = AtomicUsize::new(0);
        assert!(owner
            .write_once("bundle.json", |e| {
                calls.fetch_add(1, Ordering::SeqCst);
                success(e)
            })
            .is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(owner.write_once("retry.json", success).is_err());
    }
}
#[test]
fn native_concurrent_duplicates_only_one_original_can_claim_chooser() {
    let f = Fixture::new();
    let a = f.owner();
    let b = f.owner();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let handles = [a, b].map(|mut owner| {
        let barrier = Arc::clone(&barrier);
        std::thread::spawn(move || {
            barrier.wait();
            owner.retain_intent().is_ok()
        })
    });
    let results = handles.map(|h| h.join().unwrap());
    assert_eq!(results.into_iter().filter(|v| *v).count(), 1);
    assert_eq!(f.status().receipt_revision, 1);
}
#[test]
fn restarted_service_reads_prepared_original_without_adopting_it() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    drop(owner);
    let reopened = Arc::new(CoordinatorService::new(
        Store::open(f.dir.path().join("skills.db"), &KEY).unwrap(),
    ));
    let session = Arc::new(reopened.begin_execution_lifecycle().unwrap());
    match reopened
        .prepare_skill_save(&session, &f.request, &f.blobs)
        .unwrap()
    {
        SkillSavePreparation::Historical(view) => assert_eq!(view.stage, SkillSaveStage::Prepared),
        SkillSavePreparation::Original(_) => panic!("restart minted owner"),
    }
}
#[test]
fn cancelled_original_is_zero_effect_terminal_and_not_reusable() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    let saved = owner.cancel_before_create().unwrap();
    assert_eq!(saved.stage, SkillSaveStage::Cancelled);
    assert_eq!(saved.written_bytes, 0);
    assert_eq!(saved.receipt_revision, 2);
    assert!(owner.prepared.is_none());
    assert!(owner.write_once("never.json", success).is_err());
    assert_eq!(saved, f.status());
}
#[test]
fn callback_panic_records_uncertainty_and_cannot_repeat() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    let saved = owner
        .write_once("partial.json", |_| panic!("synthetic writer panic"))
        .unwrap();
    assert_eq!(saved.stage, SkillSaveStage::RecoveryRequired);
    assert!(owner.write_once("never.json", success).is_err());
    assert_eq!(f.status(), saved);
}
#[test]
fn damaged_original_q_footprint_head_or_schema_refuses_before_writer() {
    for damage in ["q", "footprint", "head", "schema"] {
        let f = Fixture::new();
        let mut owner = f.owner();
        owner.retain_intent().unwrap();
        let c = f.connection();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        let original = format!(
            "project-skills-export:v1:{}:{}:1",
            f.request.scope.expected_project_id, f.request.save_request_id
        );
        match damage {
            "q" => {
                let q = format!(
                    "execution-continuity:receipt:v1:{}",
                    sha(original.as_bytes())
                );
                assert_eq!(
                    c.execute("DELETE FROM commands WHERE command_id=?1", [q])
                        .unwrap(),
                    1
                );
            }
            "footprint" => {
                let key = format!(
                    "execution.continuity.footprint.v1.{}",
                    sha(original.as_bytes())
                );
                assert_eq!(
                    c.execute("DELETE FROM projections WHERE projection_key=?1", [key])
                        .unwrap(),
                    1
                );
            }
            "head" => {
                assert_eq!(
                    c.execute(
                        "DELETE FROM projections WHERE projection_key=?1",
                        [journal::key(&f.request)]
                    )
                    .unwrap(),
                    1
                );
            }
            _ => {
                c.pragma_update(None, "ignore_check_constraints", true)
                    .unwrap();
                assert_eq!(
                    c.execute(
                        "UPDATE events SET schema_version=2 WHERE kind='projectSkillsExportV1'",
                        []
                    )
                    .unwrap(),
                    1
                );
            }
        }
        drop(c);
        let calls = AtomicUsize::new(0);
        assert!(owner
            .write_once("never.json", |e| {
                calls.fetch_add(1, Ordering::SeqCst);
                success(e)
            })
            .is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(f.service.skill_save_status(&f.session, &f.request).is_err());
    }
}
#[test]
fn same_uuid_with_different_scope_or_reference_is_not_a_second_original() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    let mut other = f.request.clone();
    other.expected_registry_revision += 1;
    assert!(f
        .service
        .prepare_skill_save(&f.session, &other, &f.blobs)
        .is_err());
    assert_eq!(f.status().request, f.request);
}
#[test]
fn protected_q_survivor_cannot_become_a_known_own_intent_after_original_loss() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    drop(owner);
    let c = f.connection();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    let command = format!(
        "project-skills-export:v1:{}:{}:1",
        f.request.scope.expected_project_id, f.request.save_request_id
    );
    let key = journal::key(&f.request);
    assert_eq!(
        c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
            .unwrap(),
        1
    );
    assert_eq!(
        c.execute(
            "DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",
            [&command]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        c.execute(
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            [&command]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        c.execute("DELETE FROM projections WHERE projection_key=?1", [&key])
            .unwrap(),
        1
    );
    assert_eq!(
        c.execute(
            "DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
            [&key]
        )
        .unwrap(),
        1
    );
    let q = format!(
        "execution-continuity:receipt:v1:{}",
        sha(command.as_bytes())
    );
    assert_eq!(
        c.query_row(
            "SELECT COUNT(*) FROM commands WHERE command_id=?1",
            [q],
            |r| r.get::<_, u64>(0)
        )
        .unwrap(),
        1
    );
    drop(c);
    // Read preparation carries no chooser grant. Actual own-intent publication
    // must still refuse the independent retained Q before any external effect.
    match f
        .service
        .prepare_skill_save(&f.session, &f.request, &f.blobs)
    {
        Ok(SkillSavePreparation::Original(mut replacement)) => {
            assert!(replacement.retain_intent().is_err());
            assert!(replacement
                .write_once("never.json", |_| panic!("no file callback"))
                .is_err());
        }
        Err(_) => {}
        Ok(SkillSavePreparation::Historical(_)) => panic!("lost original was reported intact"),
    }
}

#[path = "skills_export_history_tests.rs"]
mod history_tests;
