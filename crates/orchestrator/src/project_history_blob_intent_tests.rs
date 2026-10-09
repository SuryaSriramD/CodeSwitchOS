//! Genuine import -> expected reference -> encrypted blob -> final receipt joins.
use super::super::blob_intent;
use super::*;
use codeswitch_storage::InventoryResourceKind;

fn intent_key(f: &Fixture, r: &HistoryImportRequest) -> String {
    format!(
        "project.history.blob-intent.v1.{}.{}",
        f.project, r.command_id
    )
}
fn intent_command(f: &Fixture, r: &HistoryImportRequest) -> String {
    format!(
        "project-history-blob-intent:v1:{}:{}",
        f.project, r.command_id
    )
}
fn expected(p: &PreparedHistoryPreview) -> BlobRef {
    BlobRef {
        hash: sha(p.documents[0].text.as_bytes()),
        size: p.documents[0].text.len() as u64,
    }
}
fn import(
    f: &Fixture,
    r: &HistoryImportRequest,
    p: Option<&PreparedHistoryPreview>,
) -> Result<HistoryReceipt> {
    f.service.import_project_history(&f.session, r, p, &f.blobs)
}
fn commands(f: &Fixture) -> u64 {
    let mut scan = f
        .service
        .store
        .begin_deletion_inventory(&f.project.to_string())
        .unwrap();
    loop {
        let page = scan.next_page(128).unwrap();
        if page.complete {
            return page.totals.commands;
        }
    }
}
fn damage(f: &Fixture, sql: &str, id: &str) {
    let c = rusqlite::Connection::open(f.dir.path().join("history.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "57".repeat(32)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(c.execute(sql, [id]).unwrap(), 1);
}
#[test]
fn expected_reference_survives_unknown_intent_reply_before_any_blob_or_history() {
    let f = Fixture::new();
    let p = f.preview("Retained before content publication.");
    let r = f.request(&p);
    blob_intent::fail_after_intent();
    assert!(import(&f, &r, Some(&p)).is_err());
    assert!(f.blobs.get(&expected(&p)).is_err());
    assert!(f.list().items.is_empty());
    let original = f
        .service
        .store
        .authenticated_command_projection(&intent_key(&f, &r), &intent_command(&f, &r))
        .unwrap()
        .unwrap();
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    let resource = inventory
        .resources
        .iter()
        .find(|v| v.resource.identity == expected(&p).hash)
        .unwrap();
    assert_eq!(resource.resource.kind, InventoryResourceKind::Blob);
    assert_eq!(resource.reference_count, 3);
    assert!(!resource.physical_state_verified && !inventory.confirmation_available);
    assert!(import(&f, &r, None).is_err());
    let result = import(&f, &r, Some(&p)).unwrap();
    assert!(!result.duplicate);
    assert_eq!(
        f.service
            .store
            .authenticated_command_projection(&intent_key(&f, &r), &intent_command(&f, &r))
            .unwrap()
            .unwrap()
            .projection,
        original.projection
    );
    assert!(f.blobs.get(&expected(&p)).is_ok());
}
#[test]
fn failed_final_save_keeps_real_blob_referenced_and_retry_uses_same_intent() {
    let f = Fixture::new();
    let p = f.preview("Stored bytes with no final history receipt.");
    let r = f.request(&p);
    FAIL_COMMIT.set(true);
    assert!(import(&f, &r, Some(&p)).is_err());
    assert_eq!(
        f.blobs.get(&expected(&p)).unwrap(),
        p.documents[0].text.as_bytes()
    );
    assert!(f.list().items.is_empty());
    let count = commands(&f);
    assert!(import(&f, &r, None).is_err());
    assert_eq!(commands(&f), count);
    assert!(!import(&f, &r, Some(&p)).unwrap().duplicate);
    assert!(import(&f, &r, None).unwrap().duplicate);
}
#[test]
fn failed_and_successful_imports_share_the_same_physical_blob_across_projects() {
    let mut f = Fixture::new();
    let first = f.project;
    let p = f.preview("Shared data with an interrupted owner.");
    let r = f.request(&p);
    FAIL_COMMIT.set(true);
    assert!(import(&f, &r, Some(&p)).is_err());
    f.project = f.register("second-expected-owner");
    f.import("Shared data with an interrupted owner.");
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&first.to_string())
        .unwrap();
    let resource = inventory
        .resources
        .iter()
        .find(|v| v.resource.identity == expected(&p).hash)
        .unwrap();
    assert!(resource.shared && resource.ownership_coverage_complete);
    assert_eq!(
        resource
            .referenced_by_projects
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([first.to_string(), f.project.to_string()])
    );
    assert!(!inventory.confirmation_available && !inventory.physical_blob_inventory_complete);
    assert_eq!(
        std::fs::read_dir(f.dir.path().join("blobs"))
            .unwrap()
            .count(),
        1
    );
}
#[test]
fn damaged_expected_original_or_head_never_allows_put_or_replacement() {
    for mode in 0..3 {
        let f = Fixture::new();
        let p = f.preview("Expected reference must retain exact original.");
        let r = f.request(&p);
        blob_intent::fail_after_intent();
        assert!(import(&f, &r, Some(&p)).is_err());
        match mode {
            0 => damage(
                &f,
                "DELETE FROM projections WHERE projection_key=?1",
                &intent_key(&f, &r),
            ),
            1 => damage(
                &f,
                "DELETE FROM commands WHERE command_id=?1",
                &intent_command(&f, &r),
            ),
            _ => damage(
                &f,
                "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                &intent_key(&f, &r),
            ),
        }
        assert!(import(&f, &r, Some(&p)).is_err());
        assert!(f.blobs.get(&expected(&p)).is_err());
        assert!(f.list().items.is_empty());
    }
}
#[test]
fn exact_final_lost_ack_recovers_before_missing_blob_and_expected_head() {
    let f = Fixture::new();
    let p = f.preview("Original final receipt remains sufficient for history ACK.");
    let r = f.request(&p);
    LOST_ACK.set(true);
    assert!(import(&f, &r, Some(&p)).is_err());
    let source = f
        .service
        .store
        .load_command_evidence(&key(f.project), &command_key(f.project, r.command_id))
        .unwrap();
    std::fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", expected(&p).hash)),
    )
    .unwrap();
    damage(
        &f,
        "DELETE FROM projections WHERE projection_key=?1",
        &intent_key(&f, &r),
    );
    let receipt = import(&f, &r, None).unwrap();
    assert!(receipt.duplicate);
    assert!(f.blobs.get(&expected(&p)).is_err());
    assert!(f
        .service
        .store
        .load_projection(&intent_key(&f, &r))
        .unwrap()
        .is_none());
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&key(f.project), &command_key(f.project, r.command_id))
            .unwrap(),
        source
    );
}
#[test]
fn deletion_before_import_prevents_expected_reference_and_blob_publication() {
    let f = Fixture::new();
    let p = f.preview("Prepared source cannot override deletion.");
    let r = f.request(&p);
    f.service.store.commit_with_inventory(&crate::project_lifecycle::project_lifecycle_key(f.project),0,"delete-before-import",&serde_json::json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleting"}),&[],&[],&[],&codeswitch_storage::CommitInventory::project(&f.project.to_string(),0)).unwrap();
    assert!(import(&f, &r, Some(&p)).is_err());
    assert!(f
        .service
        .store
        .load_projection(&intent_key(&f, &r))
        .unwrap()
        .is_none());
    assert!(f.blobs.get(&expected(&p)).is_err());
}

#[test]
fn damaged_original_q_footprint_or_event_schema_refuses_before_any_blob() {
    for mode in 0..3 {
        let f = Fixture::new();
        let p = f.preview("A damaged retained proof cannot authorize publication.");
        let r = f.request(&p);
        blob_intent::fail_after_intent();
        assert!(import(&f, &r, Some(&p)).is_err());
        let c = rusqlite::Connection::open(f.dir.path().join("history.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "57".repeat(32)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        if mode == 2 {
            c.pragma_update(None, "ignore_check_constraints", true)
                .unwrap();
            assert_eq!(c.execute("UPDATE events SET schema_version=2 WHERE kind='projectHistoryBlobIntentV1' AND project_id=?1", [f.project.to_string()]).unwrap(), 1);
        } else {
            let selector = if mode == 0 {
                "command_id"
            } else {
                "json_extract(projection_json,'$.footprint.command')"
            };
            let sql = format!("SELECT {selector} FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1");
            let command: String = c
                .query_row(&sql, [intent_command(&f, &r)], |row| row.get(0))
                .unwrap();
            assert_eq!(
                c.execute("DELETE FROM commands WHERE command_id=?1", [command])
                    .unwrap(),
                1
            );
        }
        let before: u64 = c
            .query_row("SELECT COUNT(*) FROM commands", [], |row| row.get(0))
            .unwrap();
        assert!(import(&f, &r, Some(&p)).is_err());
        assert_eq!(
            c.query_row("SELECT COUNT(*) FROM commands", [], |row| row
                .get::<_, u64>(0))
                .unwrap(),
            before
        );
        assert!(f.blobs.get(&expected(&p)).is_err());
        assert!(f.list().items.is_empty());
        assert!(f
            .service
            .store
            .load_command_projection(&key(f.project), &command_key(f.project, r.command_id))
            .unwrap()
            .is_none());
    }
}
#[test]
fn original_guard_recipe_is_retained_when_current_execution_revision_advances() {
    let f = Fixture::new();
    let p = f.preview("The original proof remains historical across later bookkeeping.");
    let r = f.request(&p);
    blob_intent::fail_after_intent();
    assert!(import(&f, &r, Some(&p)).is_err());
    let original = f
        .service
        .store
        .load_command_projection(&intent_key(&f, &r), &intent_command(&f, &r))
        .unwrap()
        .unwrap();
    // A genuine unrelated writer reservation advances execution without
    // changing this preview's original Core or selected project generation.
    let execution = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let _writer = f
        .service
        .reserve_direct_chat_writer(&f.session, f.project, f.project_revision(), Uuid::new_v4())
        .unwrap();
    assert!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .revision
            > execution.revision
    );
    assert!(!import(&f, &r, Some(&p)).unwrap().duplicate);
    assert_eq!(
        f.service
            .store
            .load_command_projection(&intent_key(&f, &r), &intent_command(&f, &r))
            .unwrap(),
        Some(original)
    );
}
