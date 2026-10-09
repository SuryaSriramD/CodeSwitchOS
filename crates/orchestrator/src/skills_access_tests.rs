//! Fresh content access and original native export consumer boundaries.
use super::*;
use codeswitch_storage::CommitInventory;
use std::sync::Arc;
thread_local! {
    static DELETE_BEFORE_BODY: Cell<bool> = const { Cell::new(false) };
}
pub(in crate::skills) fn before_body(
    service: &CoordinatorService,
    scope: &SkillScope,
) -> Result<()> {
    if DELETE_BEFORE_BODY.replace(false) {
        fence(service, scope.expected_project_id, "deleting");
    }
    Ok(())
}
fn fence(service: &CoordinatorService, project: Uuid, state: &str) {
    let key = crate::project_lifecycle::project_lifecycle_key(project);
    let revision = service
        .store
        .load_projection(&key)
        .unwrap()
        .map_or(0, |p| p.revision);
    service.store.commit_with_inventory(
        &key, revision, &Uuid::new_v4().to_string(),
        &serde_json::json!({"schema_version":1,"project_id":project,"generation":revision+1,"state":state}),
        &[], &[], &[], &CommitInventory::project(&project.to_string(), 0),
    ).unwrap();
}
fn raw(path: &std::path::Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(path).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "56".repeat(32)))
        .unwrap();
    c
}
fn count(dir: &std::path::Path) -> u64 {
    raw(&dir.join("skills.db"))
        .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}
#[test]
fn deleting_deleted_and_damaged_lifecycle_refuse_all_fresh_skill_reads() {
    for state in ["deleting", "deleted", "missing", "changed"] {
        let f = Fixture::new();
        let (reference, _) = f.import(&package("read-fence"));
        let request = f.scope_request(&reference);
        f.service
            .skills()
            .change_scope(&f.session, &request)
            .unwrap();
        let scope = f.scope();
        if matches!(state, "missing" | "changed") {
            fence(&f.service, f.project, "active");
            let c = raw(&f.dir.path().join("skills.db"));
            c.pragma_update(None, "foreign_keys", false).unwrap();
            let key = crate::project_lifecycle::project_lifecycle_key(f.project);
            let sql = if state == "missing" {
                "DELETE FROM projections WHERE projection_key=?1"
            } else {
                "UPDATE projections SET value_json='{}' WHERE projection_key=?1"
            };
            assert_eq!(c.execute(sql, [&key]).unwrap(), 1);
        } else {
            fence(&f.service, f.project, state);
        }
        let before = count(f.dir.path());
        let registry = f.service.skills();
        assert!(registry.validate_scope(&f.session, &scope).is_err());
        assert!(registry.list(&f.session, &scope, None, 0, 16).is_err());
        assert!(registry
            .inspect(&f.session, &scope, &reference, &target())
            .is_err());
        assert!(registry
            .selection_pin(&f.session, &scope, &reference, &target())
            .is_err());
        assert!(registry
            .export(&f.session, &scope, &reference, &f.blobs)
            .is_err());
        assert_eq!(count(f.dir.path()), before);
    }
}
#[test]
fn original_acks_and_explicit_disable_survive_deletion_but_enable_does_not() {
    let f = Fixture::new();
    let p = f.preview(&package("negative"));
    let import = f.request(&p);
    let imported = f
        .service
        .skills()
        .commit_import(&f.session, &import, Some(&p), &f.blobs)
        .unwrap();
    let enable = f.scope_request(&import.reference);
    let enabled = f
        .service
        .skills()
        .change_scope(&f.session, &enable)
        .unwrap();
    let revision = f.rev();
    fence(&f.service, f.project, "deleting");
    assert!(
        f.service
            .skills()
            .commit_import(&f.session, &import, None, &f.blobs)
            .unwrap()
            .duplicate
    );
    assert_eq!(
        f.service
            .skills()
            .receipt(&f.session, f.project, import.command_id)
            .unwrap()
            .unwrap()
            .source,
        imported.source
    );
    assert_eq!(
        f.service
            .skills()
            .change_scope(&f.session, &enable)
            .unwrap()
            .source,
        enabled.source
    );
    let fresh_enable = SkillScopeRequest {
        command_id: Uuid::new_v4(),
        expected_registry_revision: revision,
        ..enable.clone()
    };
    let before = count(f.dir.path());
    assert!(f
        .service
        .skills()
        .change_scope(&f.session, &fresh_enable)
        .is_err());
    assert_eq!(count(f.dir.path()), before);
    let disable = SkillScopeRequest {
        desired_enabled: false,
        ..fresh_enable
    };
    assert!(
        !f.service
            .skills()
            .change_scope(&f.session, &disable)
            .unwrap()
            .duplicate
    );
    assert!(
        f.service
            .skills()
            .change_scope(&f.session, &disable)
            .unwrap()
            .duplicate
    );
}
#[test]
fn deletion_after_metadata_preview_refuses_body_and_export_result() {
    let f = Fixture::new();
    let (reference, _) = f.import(&package("body-boundary"));
    DELETE_BEFORE_BODY.set(true);
    assert!(f
        .service
        .skills()
        .export(&f.session, &f.scope(), &reference, &f.blobs)
        .is_err());
    assert!(!DELETE_BEFORE_BODY.get());
    assert!(crate::project_lifecycle::active_project_fence(&f.service.store, f.project).is_err());
}
#[test]
fn admitted_conversation_writer_is_not_permission_for_deleted_skill_content() {
    let f = Fixture::new();
    let (reference, _) = f.import(&package("delivery"));
    approve_conversation(&f, &reference);
    let writer = f
        .service
        .reserve_direct_chat_writer(
            &f.session,
            f.project,
            f.scope().expected_project_revision,
            Uuid::new_v4(),
        )
        .unwrap();
    assert!(f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Codex,
            &f.blobs
        )
        .is_ok());
    fence(&f.service, f.project, "deleting");
    let before = count(f.dir.path());
    assert!(f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Codex,
            &f.blobs
        )
        .is_err());
    assert_eq!(count(f.dir.path()), before);
}
struct Owned {
    _dir: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    scope: SkillScope,
    reference: SkillVersionRef,
    revision: u64,
}
impl Owned {
    fn new() -> Self {
        let f = Fixture::new();
        let (reference, _) = f.import(&package("retained-export"));
        let scope = f.scope();
        let revision = f.rev();
        Self {
            _dir: f.dir,
            service: Arc::new(f.service),
            session: Arc::new(f.session),
            blobs: Arc::new(f.blobs),
            scope,
            reference,
            revision,
        }
    }
    fn prepare(&self) -> PreparedSkillExport {
        self.service
            .prepare_skill_export(
                &self.session,
                &self.scope,
                self.revision,
                &self.reference,
                &self.blobs,
            )
            .unwrap()
    }
}
#[test]
fn saved_preview_cannot_write_after_deletion_new_generation_or_core_restart() {
    for state in ["deleting", "deleted", "active", "restart"] {
        let f = Owned::new();
        let original = f.prepare();
        if state == "restart" {
            f.service.begin_execution_lifecycle().unwrap();
        } else {
            fence(&f.service, f.scope.expected_project_id, state);
        }
        let before = count(f._dir.path());
        let called = Cell::new(false);
        assert!(original
            .consume(|_| {
                called.set(true);
                Ok(())
            })
            .is_err());
        assert!(!called.get());
        assert_eq!(count(f._dir.path()), before);
    }
}
#[test]
fn missing_original_bundle_after_chooser_refuses_native_writer() {
    let f = Owned::new();
    let original = f.prepare();
    let hash = original.view().content_hash.clone();
    std::fs::remove_file(f._dir.path().join("blobs").join(format!("{hash}.blob"))).unwrap();
    let called = Cell::new(false);
    assert!(original
        .consume(|_| {
            called.set(true);
            Ok(())
        })
        .is_err());
    assert!(!called.get());
}
#[test]
fn exact_consumer_keeps_original_resources_and_propagates_single_write_failure() {
    let f = Owned::new();
    let original = f.prepare();
    let expected = original.view().clone();
    let service = Arc::downgrade(&f.service);
    let before = count(f._dir.path());
    drop(f.service);
    drop(f.session);
    drop(f.blobs);
    let called = Cell::new(0);
    assert!(original
        .consume::<()>(|view| {
            called.set(called.get() + 1);
            assert_eq!(view, &expected);
            assert!(service.upgrade().is_some());
            Err(Error::Persistence(
                "synthetic lost local write reply".into(),
            ))
        })
        .is_err());
    assert_eq!(called.get(), 1);
    assert!(service.upgrade().is_none());
    // Source reads/consumption never publish a new registry command.
    assert_eq!(count(f._dir.path()), before);
}
#[test]
fn exact_read_only_consumer_preserves_export_bytes_and_registry_revision() {
    let f = Owned::new();
    let original = f.prepare();
    let expected = f
        .service
        .skills()
        .export(&f.session, &f.scope, &f.reference, &f.blobs)
        .unwrap();
    let before = count(f._dir.path());
    assert_eq!(original.consume(|view| Ok(view.clone())).unwrap(), expected);
    assert_eq!(count(f._dir.path()), before);
    assert!(f
        .service
        .prepare_skill_export(&f.session, &f.scope, f.revision + 1, &f.reference, &f.blobs)
        .is_err());
}
