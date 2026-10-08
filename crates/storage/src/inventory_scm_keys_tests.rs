use super::*;
use serde_json::json;
const KEY: [u8; 32] = [218; 32];
const PROJECT: &str = "00000000-0000-4000-8000-000000000031";
fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("scm.db"), &KEY).unwrap();
    (dir, store)
}
fn name(run: Uuid) -> String {
    format!("{PREFIX}{run}")
}
fn command(run: Uuid, revision: u64) -> String {
    format!("{COMMAND_PREFIX}{run}:{revision}")
}
fn save(store: &Store, run: Uuid, revision: u64) {
    let value = json!({"requestId":run,"projectId":PROJECT,"revision":revision});
    store
        .commit_with_inventory(
            &name(run),
            revision - 1,
            &command(run, revision),
            &value,
            &[NewEvent::new(
                PROJECT,
                "sourceControlOperation",
                value.clone(),
            )],
            &[],
            &[],
            &CommitInventory::project(PROJECT, 1),
        )
        .unwrap();
}
fn incomplete(entry: &ScmOperationEvidence) {
    assert!(!entry.retained_family_complete());
    assert!(matches!(entry.latest(), NativeLatestEvidence::Unproven));
}
#[test]
fn complete_family_is_numeric_and_binds_all_original_event_bytes() {
    let (_dir, store) = fixture();
    let run = Uuid::new_v4();
    for revision in 1..=12 {
        save(&store, run, revision);
    }
    let gate = store.dispatch_guard().unwrap();
    let capture = store.observe_scm_operation_keys(&gate).unwrap();
    assert!(capture.event_coverage_complete());
    assert_eq!(capture.keys(), [name(run)]);
    let entry = &capture.entries()[0];
    assert!(entry.retained_family_complete());
    assert_eq!(
        entry
            .records()
            .iter()
            .map(|r| r.proof().result.revision)
            .collect::<Vec<_>>(),
        (1..=12).collect::<Vec<_>>()
    );
    assert!(
        matches!(entry.original(),NativeCommandEvidence::Authenticated(original) if original.command_id()==command(run,1))
    );
    assert!(
        matches!(entry.latest(),NativeLatestEvidence::Authenticated(latest) if latest.result.revision==12)
    );
    assert_eq!(capture.events().len(), 12);
    for record in entry.records() {
        assert_eq!(record.events().len(), 1);
        assert_eq!(
            record.events()[0].ownership(),
            Some(&InventoryOwnership::project(PROJECT))
        );
        assert_eq!(record.events()[0].schema_version(), 1);
        assert_eq!(
            record.events()[0].event(),
            capture.events()[record.proof().result.revision as usize - 1].event()
        );
    }
    store.validate_scm_operation_keys(&gate, &capture).unwrap();
}
#[test]
fn command_inventory_or_commit_only_survivor_remains_unproven_after_reopen() {
    for commit_only in [false, true] {
        let (dir, store) = fixture();
        let run = Uuid::new_v4();
        save(&store, run, 1);
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            let id = command(run, 1);
            c.execute("DELETE FROM event_search WHERE rowid IN (SELECT sequence FROM events WHERE project_id=?1 AND kind='sourceControlOperation')", [PROJECT]).unwrap();
            c.execute("DELETE FROM outbox WHERE event_sequence IN (SELECT sequence FROM events WHERE project_id=?1 AND kind='sourceControlOperation')", [PROJECT]).unwrap();
            c.execute("DELETE FROM data_inventory_records WHERE origin_command_id=?1 AND record_kind!='command'", [&id]).unwrap();
            c.execute(
                "DELETE FROM events WHERE project_id=?1 AND kind='sourceControlOperation'",
                [PROJECT],
            )
            .unwrap();
            c.execute("DELETE FROM commands WHERE command_id=?1", [&id])
                .unwrap();
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [name(run)],
            )
            .unwrap();
            if commit_only {
                c.execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1", [&id]).unwrap();
            } else {
                c.execute(
                    "DELETE FROM data_inventory_commits WHERE command_id=?1",
                    [&id],
                )
                .unwrap();
            }
        }
        drop(store);
        let store = Store::open(dir.path().join("scm.db"), &KEY).unwrap();
        let gate = store.dispatch_guard().unwrap();
        let capture = store.observe_scm_operation_keys(&gate).unwrap();
        assert_eq!(capture.keys(), [name(run)]);
        assert!(capture.events().is_empty());
        assert!(capture.execution_projection().is_none());
        incomplete(&capture.entries()[0]);
        assert!(matches!(
            capture.entries()[0].original(),
            NativeCommandEvidence::Unproven
        ));
    }
}
#[test]
fn removed_current_head_cannot_hide_authenticated_original() {
    let (_dir, store) = fixture();
    let run = Uuid::new_v4();
    save(&store, run, 1);
    {
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [name(run)],
        )
        .unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    let capture = store.observe_scm_operation_keys(&gate).unwrap();
    incomplete(&capture.entries()[0]);
    assert!(matches!(
        capture.entries()[0].original(),
        NativeCommandEvidence::Authenticated(_)
    ));
}
#[test]
fn retained_revision10_prevents_coherent_revision9_head_rollback() {
    let (_dir, store) = fixture();
    let run = Uuid::new_v4();
    for revision in 1..=9 {
        save(&store, run, revision);
    }
    let head = store.load_projection(&name(run)).unwrap().unwrap();
    let inventory:(String,String,String)=store.lock().unwrap().query_row("SELECT content_hash,ownership_json,origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[name(run)],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    save(&store, run, 10);
    {
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute(
            "DELETE FROM commands WHERE command_id=?1",
            [command(run, 10)],
        )
        .unwrap();
        c.execute("DELETE FROM events WHERE sequence=10", [])
            .unwrap();
        c.execute(
            "UPDATE projections SET revision=?2,value_json=?3 WHERE projection_key=?1",
            params![
                name(run),
                head.revision,
                serde_json::to_string(&head.value).unwrap()
            ],
        )
        .unwrap();
        c.execute("UPDATE data_inventory_records SET content_hash=?2,ownership_json=?3,origin_command_id=?4 WHERE record_kind='projection' AND record_id=?1",params![name(run),inventory.0,inventory.1,inventory.2]).unwrap();
    }
    assert_eq!(
        store
            .authenticated_latest_projection(&name(run))
            .unwrap()
            .unwrap()
            .result
            .revision,
        9
    );
    let gate = store.dispatch_guard().unwrap();
    let capture = store.observe_scm_operation_keys(&gate).unwrap();
    incomplete(&capture.entries()[0]);
}
#[test]
fn malformed_interior_or_fully_removed_revision_blocks_contiguous_family() {
    for malformed in [false, true] {
        let (_dir, store) = fixture();
        let run = Uuid::new_v4();
        for revision in 1..=3 {
            save(&store, run, revision);
        }
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if malformed {
                c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('command',?1,?1,?2,?3)",params![format!("scm:{run}:bogus"),"a".repeat(64),"{\"application\":false,\"projects\":[]}"]).unwrap();
            } else {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [command(run, 2)],
                )
                .unwrap();
                c.execute(
                    "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
                    [command(run, 2)],
                )
                .unwrap();
                c.execute(
                    "DELETE FROM data_inventory_commits WHERE command_id=?1",
                    [command(run, 2)],
                )
                .unwrap();
            }
        }
        let gate = store.dispatch_guard().unwrap();
        let capture = store.observe_scm_operation_keys(&gate).unwrap();
        incomplete(&capture.entries()[0]);
    }
}
#[test]
fn event_only_and_uninventoried_originals_are_not_complete_absence() {
    let (_dir, store) = fixture();
    let run = Uuid::new_v4();
    store
        .commit(
            "unrelated-primary",
            0,
            "event-only",
            &json!({}),
            &[NewEvent::new(
                PROJECT,
                "sourceControlRejected",
                json!({"requestId":run}),
            )],
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let capture = store.observe_scm_operation_keys(&gate).unwrap();
    assert_eq!(capture.keys(), [name(run)]);
    assert!(capture.event_coverage_complete());
    assert_eq!(capture.events().len(), 1);
    assert!(capture.events()[0].ownership().is_none());
    incomplete(&capture.entries()[0]);
}
#[test]
fn more_than10000_unrelated_events_do_not_consume_scm_coverage_budget() {
    let (_dir, store) = fixture();
    for batch in 0..11 {
        let events = (0..1000)
            .map(|row| NewEvent::new(PROJECT, "unrelatedHistory", json!({"row":batch*1000+row})))
            .collect::<Vec<_>>();
        store
            .commit(
                "unrelated-history",
                batch,
                &format!("unrelated-{batch}"),
                &json!({"batch":batch}),
                &events,
            )
            .unwrap();
    }
    let run = Uuid::new_v4();
    save(&store, run, 1);
    save(&store, run, 2);
    let gate = store.dispatch_guard().unwrap();
    let capture = store.observe_scm_operation_keys(&gate).unwrap();
    assert!(capture.event_coverage_complete());
    assert_eq!(capture.events().len(), 2);
    assert!(capture.events()[0].event().sequence > 10000);
    assert!(capture.entries()[0].retained_family_complete());
    let plan=store.lock().unwrap().prepare("EXPLAIN QUERY PLAN SELECT sequence FROM events INDEXED BY events_kind_sequence WHERE kind=?1 ORDER BY sequence LIMIT 4097").unwrap().query_map([KINDS[0]],|r|r.get::<_,String>(3)).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap();
    assert!(plan
        .iter()
        .any(|row| row.contains("SEARCH") && row.contains("events_kind_sequence")));
    assert!(!plan.iter().any(|row| row.contains("TEMP B-TREE")));
}
#[test]
fn scm_event_overflow_is_explicit_incomplete_not_truncated_success() {
    let (_dir, store) = fixture();
    let run = Uuid::new_v4();
    {
        let mut c = store.lock().unwrap();
        let tx = c.transaction().unwrap();
        for n in 0..4097 {
            tx.execute("INSERT INTO events(event_id,project_id,kind,payload_json,recorded_at,schema_version) VALUES(?1,?2,'sourceControlOperation',?3,'time',1)",params![format!("event-{n}"),PROJECT,json!({"requestId":run}).to_string()]).unwrap();
        }
        tx.commit().unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    let capture = store.observe_scm_operation_keys(&gate).unwrap();
    assert!(!capture.event_coverage_complete());
    assert_eq!(capture.events().len(), 4096);
    incomplete(&capture.entries()[0]);
}
#[test]
fn census_recheck_detects_exact_fact_changes_and_rejects_foreign_instance() {
    let (dir, store) = fixture();
    let run = Uuid::new_v4();
    save(&store, run, 1);
    let gate = store.dispatch_guard().unwrap();
    let mut capture = store.observe_scm_operation_keys(&gate).unwrap();
    capture.entries[0].records.clear();
    assert!(store.validate_scm_operation_keys(&gate, &capture).is_err());
    let capture = store.observe_scm_operation_keys(&gate).unwrap();
    drop(gate);
    let other = Store::open(dir.path().join("scm.db"), &KEY).unwrap();
    let gate = other.dispatch_guard().unwrap();
    assert!(other.validate_scm_operation_keys(&gate, &capture).is_err());
    drop(gate);
    drop(other);
    save(&store, run, 2);
    let gate = store.dispatch_guard().unwrap();
    assert!(store.validate_scm_operation_keys(&gate, &capture).is_err());
}
#[test]
fn missing_or_partial_kind_index_errors_before_claiming_empty_domain() {
    for ddl in ["", "CREATE INDEX events_kind_sequence ON events(kind,sequence) WHERE kind='sourceControlOperation'"] {
        let (_dir,store)=fixture();store.lock().unwrap().execute_batch(&format!("DROP INDEX events_kind_sequence;{ddl}")).unwrap();
        let gate=store.dispatch_guard().unwrap();assert!(store.observe_scm_operation_keys(&gate).is_err());
    }
}

#[test]
fn retained_candidate4097_refuses_instead_of_clipping_discovery() {
    let (_dir, store) = fixture();
    {
        let mut c = store.lock().unwrap();
        let tx = c.transaction().unwrap();
        for n in 1..=4097 {
            tx.execute(
                "INSERT INTO projections VALUES(?1,1,'{}')",
                [name(Uuid::from_u128(n))],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    assert!(matches!(
        store.observe_scm_operation_keys(&gate),
        Err(Error::InvalidInput)
    ));
}
