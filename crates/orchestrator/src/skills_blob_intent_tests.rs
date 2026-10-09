//! Actual inert Skills import, expected-blob ownership and lifecycle boundaries.
use super::super::blob_intent as intent;
use super::*;
use codeswitch_storage::CommitInventory;

fn key(f: &Fixture, r: &SkillImportRequest) -> String {
    format!(
        "project.skills.blob-intent.v1.{}.{}",
        f.project, r.command_id
    )
}
fn command(f: &Fixture, r: &SkillImportRequest) -> String {
    format!(
        "project-skills-blob-intent:v1:{}:{}",
        f.project, r.command_id
    )
}
fn blob(p: &PreparedSkillImport) -> BlobRef {
    BlobRef {
        hash: sha(&p.decoded.canonical),
        size: p.decoded.canonical.len() as u64,
    }
}
fn import(
    f: &Fixture,
    r: &SkillImportRequest,
    p: Option<&PreparedSkillImport>,
) -> Result<SkillReceipt> {
    f.service.skills().commit_import(&f.session, r, p, &f.blobs)
}
fn fence(f: &Fixture, state: &str) {
    let key = crate::project_lifecycle::project_lifecycle_key(f.project);
    let revision = f
        .service
        .store
        .load_projection(&key)
        .unwrap()
        .map_or(0, |p| p.revision);
    f.service.store.commit_with_inventory(&key, revision, &Uuid::new_v4().to_string(),
        &serde_json::json!({"schema_version":1,"project_id":f.project,"generation":revision+1,"state":state}),
        &[], &[], &[], &CommitInventory::project(&f.project.to_string(), 0)).unwrap();
}
fn raw(f: &Fixture) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(f.dir.path().join("skills.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "56".repeat(32)))
        .unwrap();
    c
}
fn count(f: &Fixture) -> u64 {
    raw(f)
        .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}
fn damage(f: &Fixture, sql: &str, id: &str) {
    // Only this disposable corruption connection relaxes FK consistency.
    let c = raw(f);
    c.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(c.execute(sql, [id]).unwrap(), 1);
}

#[test]
fn lost_expected_intent_reply_keeps_ownership_without_bytes_or_registry() {
    let f = Fixture::new();
    let p = f.preview(&package("expected"));
    let r = f.request(&p);
    intent::fail_after_intent();
    assert!(import(&f, &r, Some(&p)).is_err());
    assert!(f.blobs.get(&blob(&p)).is_err());
    assert_eq!(f.rev(), 0);
    let original = f
        .service
        .store
        .authenticated_command_projection(&key(&f, &r), &command(&f, &r))
        .unwrap()
        .unwrap();
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    let expected = inventory
        .resources
        .iter()
        .find(|v| v.resource.identity == blob(&p).hash)
        .unwrap();
    assert_eq!(expected.reference_count, 3);
    assert_eq!(expected.referenced_by_projects, vec![f.project.to_string()]);
    assert!(!expected.physical_state_verified && !inventory.confirmation_available);
    let before = count(&f);
    assert!(import(&f, &r, None).is_err());
    assert_eq!(count(&f), before);
    assert!(!import(&f, &r, Some(&p)).unwrap().duplicate);
    assert_eq!(
        f.service
            .store
            .authenticated_command_projection(&key(&f, &r), &command(&f, &r))
            .unwrap()
            .unwrap()
            .projection,
        original.projection
    );
}

#[test]
fn failed_final_sql_retains_original_blob_and_same_intent_for_exact_retry() {
    let f = Fixture::new();
    let p = f.preview(&package("staged"));
    let r = f.request(&p);
    FAIL.set(true);
    assert!(import(&f, &r, Some(&p)).is_err());
    assert_eq!(f.blobs.get(&blob(&p)).unwrap(), p.decoded.canonical);
    assert_eq!(f.rev(), 0);
    let original = f
        .service
        .store
        .load_command_projection(&key(&f, &r), &command(&f, &r))
        .unwrap();
    let before = count(&f);
    assert!(import(&f, &r, None).is_err());
    assert_eq!(count(&f), before);
    assert!(!import(&f, &r, Some(&p)).unwrap().duplicate);
    assert_eq!(
        f.service
            .store
            .load_command_projection(&key(&f, &r), &command(&f, &r))
            .unwrap(),
        original
    );
    let after = count(&f);
    assert!(import(&f, &r, None).unwrap().duplicate);
    assert_eq!(count(&f), after);
}

#[test]
fn unfinished_and_completed_owners_share_one_exact_bundle_across_projects() {
    let mut f = Fixture::new();
    let first = f.project;
    let bundle = package("shared-original");
    let p = f.preview(&bundle);
    let r = f.request(&p);
    FAIL.set(true);
    assert!(import(&f, &r, Some(&p)).is_err());
    f.project = f.register("other-original-owner");
    f.import(&bundle);
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&first.to_string())
        .unwrap();
    let resource = inventory
        .resources
        .iter()
        .find(|v| v.resource.identity == blob(&p).hash)
        .unwrap();
    assert_eq!(resource.reference_count, 9); // failed expected3 + other expected3/final3
    assert_eq!(
        resource
            .referenced_by_projects
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([first.to_string(), f.project.to_string()])
    );
    assert!(resource.shared && resource.ownership_coverage_complete);
    assert!(!inventory.confirmation_available && !inventory.physical_blob_inventory_complete);
    assert_eq!(
        std::fs::read_dir(f.dir.path().join("blobs"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn missing_original_head_or_body_never_authorizes_a_blob_or_replacement() {
    for kind in ["head", "original", "head-bytes"] {
        let f = Fixture::new();
        let p = f.preview(&package("damaged-original"));
        let r = f.request(&p);
        intent::fail_after_intent();
        assert!(import(&f, &r, Some(&p)).is_err());
        match kind {
            "head" => damage(
                &f,
                "DELETE FROM projections WHERE projection_key=?1",
                &key(&f, &r),
            ),
            "original" => damage(
                &f,
                "DELETE FROM commands WHERE command_id=?1",
                &command(&f, &r),
            ),
            _ => damage(
                &f,
                "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                &key(&f, &r),
            ),
        }
        let before = count(&f);
        assert!(import(&f, &r, Some(&p)).is_err());
        assert_eq!(count(&f), before);
        assert!(f.blobs.get(&blob(&p)).is_err());
        assert_eq!(f.rev(), 0);
    }
}

#[test]
fn missing_q_footprint_or_original_event_schema_refuses_before_first_blob() {
    for kind in ["q", "footprint", "schema"] {
        let f = Fixture::new();
        let p = f.preview(&package("original-proof"));
        let r = f.request(&p);
        intent::fail_after_intent();
        assert!(import(&f, &r, Some(&p)).is_err());
        let c = raw(&f);
        c.pragma_update(None, "foreign_keys", false).unwrap();
        if kind == "schema" {
            c.pragma_update(None, "ignore_check_constraints", true)
                .unwrap();
            assert_eq!(c.execute("UPDATE events SET schema_version=2 WHERE kind='projectSkillsBlobIntentV1' AND project_id=?1", [f.project.to_string()]).unwrap(), 1);
        } else {
            let selector = if kind == "q" {
                "command_id"
            } else {
                "json_extract(projection_json,'$.footprint.command')"
            };
            let sql = format!("SELECT {selector} FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1");
            let id: String = c
                .query_row(&sql, [command(&f, &r)], |row| row.get(0))
                .unwrap();
            assert_eq!(
                c.execute("DELETE FROM commands WHERE command_id=?1", [id])
                    .unwrap(),
                1
            );
        }
        drop(c);
        let before = count(&f);
        assert!(import(&f, &r, Some(&p)).is_err());
        assert_eq!(count(&f), before);
        assert!(f.blobs.get(&blob(&p)).is_err());
        assert_eq!(f.rev(), 0);
    }
}

#[test]
fn final_original_ack_survives_deleted_lifecycle_blob_and_expected_head_loss() {
    let f = Fixture::new();
    let p = f.preview(&package("final-ack"));
    let r = f.request(&p);
    LOST.set(true);
    assert!(import(&f, &r, Some(&p)).is_err());
    let original = f
        .service
        .skills()
        .receipt(&f.session, f.project, r.command_id)
        .unwrap()
        .unwrap();
    fence(&f, "deleted");
    std::fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", blob(&p).hash)),
    )
    .unwrap();
    damage(
        &f,
        "DELETE FROM projections WHERE projection_key=?1",
        &key(&f, &r),
    );
    let before = count(&f);
    let retry = import(&f, &r, None).unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.source, original.source);
    assert_eq!(count(&f), before);
    assert!(f.blobs.get(&blob(&p)).is_err());
    assert!(f
        .service
        .store
        .load_projection(&key(&f, &r))
        .unwrap()
        .is_none());
}

#[test]
fn deletion_or_new_active_generation_invalidates_original_preview_before_intent() {
    for state in ["deleting", "deleted", "active"] {
        let f = Fixture::new();
        let p = f.preview(&package("generation"));
        let r = f.request(&p);
        fence(&f, state);
        let before = count(&f);
        assert!(import(&f, &r, Some(&p)).is_err());
        assert_eq!(count(&f), before);
        assert!(f
            .service
            .store
            .load_projection(&key(&f, &r))
            .unwrap()
            .is_none());
        assert!(f.blobs.get(&blob(&p)).is_err());
        if state != "active" {
            assert!(f
                .service
                .skills()
                .preview_import(
                    &f.session,
                    &f.scope(),
                    &serde_json::to_vec(&package("new")).unwrap()
                )
                .is_err());
        }
    }
}

#[test]
fn pending_intent_does_not_override_later_deletion_or_damaged_lifecycle() {
    for damaged in [false, true] {
        let f = Fixture::new();
        let p = f.preview(&package("pending-delete"));
        let r = f.request(&p);
        intent::fail_after_intent();
        assert!(import(&f, &r, Some(&p)).is_err());
        fence(&f, "deleting");
        if damaged {
            damage(
                &f,
                "DELETE FROM projections WHERE projection_key=?1",
                &crate::project_lifecycle::project_lifecycle_key(f.project),
            );
        }
        let before = count(&f);
        assert!(import(&f, &r, Some(&p)).is_err());
        assert_eq!(count(&f), before);
        assert!(f.blobs.get(&blob(&p)).is_err());
    }
}

#[test]
fn repreview_or_changed_request_cannot_replace_original_expected_source() {
    let f = Fixture::new();
    let bundle = package("frozen-preview");
    let p = f.preview(&bundle);
    let r = f.request(&p);
    intent::fail_after_intent();
    assert!(import(&f, &r, Some(&p)).is_err());
    let second = f.preview(&bundle);
    let before = count(&f);
    assert!(import(&f, &r, Some(&second)).is_err());
    let mut replacement = f.request(&second);
    replacement.command_id = r.command_id;
    assert!(import(&f, &replacement, Some(&second)).is_err());
    assert_eq!(count(&f), before);
    assert!(f.blobs.get(&blob(&p)).is_err());
    assert!(!import(&f, &r, Some(&p)).unwrap().duplicate);
}

#[test]
fn original_intent_guards_remain_historical_after_native_execution_bookkeeping() {
    let f = Fixture::new();
    let p = f.preview(&package("original-guards"));
    let r = f.request(&p);
    intent::fail_after_intent();
    assert!(import(&f, &r, Some(&p)).is_err());
    let original = f
        .service
        .store
        .load_command_projection(&key(&f, &r), &command(&f, &r))
        .unwrap();
    let _writer = f
        .service
        .reserve_direct_chat_writer(
            &f.session,
            f.project,
            f.scope().expected_project_revision,
            Uuid::new_v4(),
        )
        .unwrap();
    assert!(!import(&f, &r, Some(&p)).unwrap().duplicate);
    assert_eq!(
        f.service
            .store
            .load_command_projection(&key(&f, &r), &command(&f, &r))
            .unwrap(),
        original
    );
}
