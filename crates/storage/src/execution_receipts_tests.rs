use super::*;
use serde_json::json;
const KEY: [u8; 32] = [241; 32];
const PROJECT: &str = "00000000-0000-4000-8000-000000000024";
fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("continuity.db"), &KEY).unwrap();
    (dir, store)
}
fn observe(store: &Store) -> ExecutionContinuityObservation {
    let gate = store.dispatch_guard().unwrap();
    store.observe_execution_continuity(&gate).unwrap()
}
fn count(store: &Store, table: &str) -> u64 {
    store
        .lock()
        .unwrap()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}
// These private writes deliberately do not notify the public CommitBoundary
// observer. A connection-local SQL fault reaches the actual protected write
// without changing that public callback contract or adding a production hook.
const PRIVATE_PROJECTION_FAULT: &str = "injected exact continuity projection fault";
fn install_private_projection_fault(c: &Connection, key: &str) {
    let key = key.replace('\'', "''");
    c.execute_batch(&format!(
        "CREATE TEMP TRIGGER continuity_private_projection_fault
         BEFORE INSERT ON main.projections WHEN NEW.projection_key='{key}'
         BEGIN SELECT RAISE(ABORT, '{PRIVATE_PROJECTION_FAULT}'); END;"
    ))
    .unwrap();
}
fn assert_private_projection_fault(result: Result<CommitResult>) {
    assert!(matches!(
        result,
        Err(Error::Database(rusqlite::Error::SqliteFailure(_, Some(message))))
            if message == PRIVATE_PROJECTION_FAULT
    ));
}
fn assert_no_private_projection_fault(c: &Connection) {
    let triggers: u64 = c.query_row(
        "SELECT COUNT(*) FROM sqlite_temp_master WHERE type='trigger' AND name='continuity_private_projection_fault'",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(triggers, 0);
}
fn continuity_row_counts(store: &Store) -> Vec<(&'static str, u64)> {
    [
        "commands",
        "events",
        "projections",
        "outbox",
        "event_search",
        "data_inventory_records",
        "data_inventory_commits",
        "data_inventory_references",
    ]
    .into_iter()
    .map(|table| (table, count(store, table)))
    .collect()
}
fn changed(store: &Store, command: &str, revision: u64) -> CommitResult {
    store
        .commit(
            EXECUTION,
            revision,
            command,
            &json!({"generation":revision+1,"privateRoot":"/private/native/worktree"}),
            &[NewEvent::new(
                PROJECT,
                "executionChanged",
                json!({"revision":revision+1}),
            )],
        )
        .unwrap()
}
fn forget_command(c: &Connection, command: &str) {
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute(
        "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
        [command],
    )
    .unwrap();
    c.execute(
        "DELETE FROM data_inventory_commits WHERE command_id=?1",
        [command],
    )
    .unwrap();
    c.execute("DELETE FROM commands WHERE command_id=?1", [command])
        .unwrap();
}
fn raw_legacy(path: &Path, version: i64) -> Connection {
    let c = open_keyed(path, &KEY, false).unwrap();
    for (number, sql) in [
        (1, include_str!("schema.sql")),
        (2, include_str!("schema_v2.sql")),
        (3, include_str!("schema_v3.sql")),
        (4, include_str!("schema_v4.sql")),
        (5, include_str!("schema_v5.sql")),
        (6, include_str!("schema_v6.sql")),
        (7, include_str!("schema_v7.sql")),
        (8, include_str!("schema_v8.sql")),
    ] {
        if number <= version {
            c.execute_batch(sql).unwrap();
        }
    }
    c.pragma_update(None, "user_version", version).unwrap();
    c
}
fn legacy_commit(c: &mut Connection, name: &str, command: &str, value: &Value) -> CommitResult {
    let tx = c.transaction().unwrap();
    let p = PreparedCommit::new_internal(name, 0, command, value, &[], &[], &[], None, 0, false)
        .unwrap();
    let result = p.apply(&tx, &KEY, &mut |_| Ok(())).unwrap();
    tx.commit().unwrap();
    result
}
#[test]
fn native_schema_zero_bootstrap_is_the_only_fresh_anchor() {
    let (_dir, store) = fixture();
    assert_eq!(count(&store, "commands"), 1);
    let view = observe(&store);
    assert_eq!(
        view.classification(),
        ExecutionContinuityClassification::FreshComplete
    );
    assert_eq!(
        view.anchor_kind(),
        ExecutionContinuityAnchorKind::FreshStore
    );
    assert_eq!(view.baseline_revision(), 0);
    assert!(view.transitions().is_empty());
    assert!(view.execution_projection().is_none());
    assert_eq!(
        store
            .lock()
            .unwrap()
            .query_row(
                "SELECT version FROM storage_format_versions WHERE format='execution_continuity'",
                [],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
        EXECUTION_CONTINUITY_FORMAT
    );
}
#[test]
fn genuine_schema_three_and_eight_migration_never_fabricates_genesis() {
    for version in [3, 8] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        let mut c = raw_legacy(&path, version);
        let result = legacy_commit(&mut c, EXECUTION, "original-core", &json!({"generation":4}));
        let first_row = original(&c, "original-core").unwrap().unwrap();
        drop(c);
        let store = Store::open(&path, &KEY).unwrap();
        assert_eq!(
            store
                .load_command_projection(EXECUTION, "original-core")
                .unwrap(),
            Some(json!({"generation":4}))
        );
        assert_eq!(
            original(&store.lock().unwrap(), "original-core")
                .unwrap()
                .unwrap(),
            first_row
        );
        let capture = observe(&store);
        assert_eq!(
            capture.classification(),
            ExecutionContinuityClassification::LegacyUnproven
        );
        assert_eq!(capture.baseline_revision(), result.revision);
        drop(store);
        let reopened = Store::open(&path, &KEY).unwrap();
        assert_eq!(
            observe(&reopened).anchor_kind(),
            ExecutionContinuityAnchorKind::LegacyUnproven
        );
    }
}
#[test]
fn empty_preexisting_schema_eight_remains_legacy_unproven() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.db");
    drop(raw_legacy(&path, 8));
    let store = Store::open(path, &KEY).unwrap();
    assert_eq!(
        observe(&store).classification(),
        ExecutionContinuityClassification::LegacyUnproven
    );
}
#[test]
fn missing_or_wrong_version_and_anchor_refuse_keyed_reopen() {
    for action in [
        "DELETE FROM storage_format_versions WHERE format='execution_continuity'",
        "UPDATE storage_format_versions SET version=2 WHERE format='execution_continuity'",
        "DELETE FROM projections WHERE projection_key='execution.continuity.anchor.v1'",
    ] {
        let (dir, store) = fixture();
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            c.execute_batch(action).unwrap();
        }
        drop(store);
        assert!(Store::open(dir.path().join("continuity.db"), &KEY).is_err());
    }
}
#[test]
fn all_originals_get_dense_changed_or_unchanged_receipts_without_rewriting_p() {
    let (_dir, store) = fixture();
    let events = [NewEvent::new(PROJECT, "note", json!({"text":"retained"}))];
    let p = store
        .commit_with_inventory(
            "notes",
            0,
            "note-one",
            &json!({"value":1}),
            &events,
            &[],
            &[],
            &CommitInventory::project(PROJECT, 1),
        )
        .unwrap();
    let original_row = original(&store.lock().unwrap(), "note-one")
        .unwrap()
        .unwrap();
    let execution_result = changed(&store, "native-core", 0);
    let nochange = store
        .commit(
            "execution.admission.v1",
            0,
            "administrative",
            &json!({"only":"display"}),
            &[],
        )
        .unwrap();
    let capture = observe(&store);
    assert_eq!(
        capture.classification(),
        ExecutionContinuityClassification::FreshComplete
    );
    assert_eq!(capture.transitions().len(), 3);
    let first = &capture.transitions()[0];
    assert_eq!(first.sequence(), 1);
    assert!(!first.changed());
    assert!(first.after_projection().is_none());
    assert_eq!(first.original().result(), &p);
    assert_eq!(first.original().events().len(), 1);
    assert_eq!(
        capture.transitions()[1].original().result(),
        &execution_result
    );
    assert_eq!(capture.transitions()[2].original().result(), &nochange);
    assert!(!capture.transitions()[2].changed());
    assert_eq!(
        original(&store.lock().unwrap(), "note-one")
            .unwrap()
            .unwrap(),
        original_row
    );
    let raw = PreparedCommit::new_internal(
        "notes",
        0,
        "note-one",
        &json!({"value":1}),
        &events,
        &[],
        &[],
        Some(&CommitInventory::project(PROJECT, 1)),
        0,
        false,
    )
    .unwrap()
    .fingerprint;
    assert_eq!(
        capture.transitions()[0].original().request_fingerprint(),
        raw
    );
    assert_eq!(
        capture.transitions()[1].before_digest(),
        capture.transitions()[0].after_digest()
    );
    assert_eq!(capture.transitions()[2].after_projection(), None);
    assert_eq!(count(&store, "events"), 2);
    assert_eq!(count(&store, "commands"), 11);
}
#[test]
fn changed_snapshot_is_private_content_and_q_is_only_a_commitment() {
    let (_dir, store) = fixture();
    changed(&store, "core-start", 0);
    let c = store.lock().unwrap();
    let row = original(&c, &receipt_command("core-start"))
        .unwrap()
        .unwrap();
    assert!(!row.projection_json.contains("/private/native/worktree"));
    let source = fixed(
        &c,
        &content_key("core-start"),
        &content_command("core-start"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        source.projection["attribution"],
        "applicationSharedUnresolved"
    );
    assert_eq!(
        source.projection["execution"]["value"]["privateRoot"],
        "/private/native/worktree"
    );
}
#[test]
fn unknown_and_malformed_execution_producers_are_refused_atomically() {
    for key in [
        "unrecognized.producer",
        "direct.chat.writer.v1.not-a-uuid",
        "source.control.operation.v1.00000000-0000-0000-0000-000000000000",
    ] {
        let (_dir, store) = fixture();
        let updates = [ProjectionUpdate {
            key: EXECUTION.into(),
            expected_revision: 0,
            value: json!({"generation":1}),
        }];
        assert!(matches!(
            store.commit_with_updates(key, 0, "unknown-original", &json!({}), &[], &updates, &[]),
            Err(Error::InvalidInput)
        ));
        assert_eq!(count(&store, "commands"), 1);
        assert!(store.load_projection(EXECUTION).unwrap().is_none());
    }
}
#[test]
fn canonical_closed_companion_producer_is_storage_attested() {
    let (_dir, store) = fixture();
    let key = format!("direct.chat.writer.v1.{}", Uuid::new_v4());
    store
        .commit_with_updates(
            &key,
            0,
            "writer:1",
            &json!({"writer":"held"}),
            &[],
            &[ProjectionUpdate {
                key: EXECUTION.into(),
                expected_revision: 0,
                value: json!({"generation":1}),
            }],
            &[],
        )
        .unwrap();
    let capture = observe(&store);
    assert_eq!(
        capture.classification(),
        ExecutionContinuityClassification::FreshComplete
    );
    assert_eq!(capture.transitions()[0].original().primary_key(), key);
    assert!(capture.transitions()[0].changed());
}
#[test]
fn reserved_continuity_keys_and_commands_have_no_generic_writer() {
    for (key, command, updates) in [
        (HEAD, "not-private", vec![]),
        ("safe", ANCHOR_COMMAND, vec![]),
        (
            "safe",
            "ordinary",
            vec![ProjectionUpdate {
                key: HEAD.into(),
                expected_revision: 0,
                value: json!({}),
            }],
        ),
    ] {
        let (_dir, store) = fixture();
        assert!(matches!(
            store.commit_with_updates(key, 0, command, &json!({}), &[], &updates, &[]),
            Err(Error::InvalidInput)
        ));
        assert_eq!(count(&store, "commands"), 1);
    }
}
#[test]
fn exact_duplicate_returns_original_without_any_new_q_or_snapshot() {
    let (_dir, store) = fixture();
    let first = changed(&store, "core-start", 0);
    let commands = count(&store, "commands");
    let duplicate = store
        .commit(
            EXECUTION,
            0,
            "core-start",
            &json!({"generation":1,"privateRoot":"/private/native/worktree"}),
            &[NewEvent::new(
                PROJECT,
                "executionChanged",
                json!({"revision":1}),
            )],
        )
        .unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(duplicate.revision, first.revision);
    assert_eq!(duplicate.first_sequence, first.first_sequence);
    assert_eq!(count(&store, "commands"), commands);
    assert_eq!(observe(&store).transitions().len(), 1);
}
#[test]
fn faults_during_p_private_source_q_and_before_commit_rollback_everything() {
    use observation::CommitBoundary::{BeforeCommit, ProjectionStaged};
    for (public_fault, private_key) in [
        (Some(ProjectionStaged), None),
        (None, Some(footprint::key("crash"))),
        (None, Some(content_key("crash"))),
        (None, Some(HEAD.to_owned())),
        (Some(BeforeCommit), None),
    ] {
        let (_dir, store) = fixture();
        let before = continuity_row_counts(&store);
        if let Some(key) = &private_key {
            install_private_projection_fault(&store.lock().unwrap(), key);
        }
        let mut projections = 0;
        let value = json!({"generation":1});
        let events = [NewEvent::new(PROJECT, "changed", json!({}))];
        let result =
            store.commit_observed(EXECUTION, 0, "crash", &value, &events, &[], &[], |point| {
                if point == ProjectionStaged {
                    projections += 1;
                }
                if Some(point) == public_fault {
                    Err(Error::IntegrityFailed)
                } else {
                    Ok(())
                }
            });
        if private_key.is_some() {
            assert_private_projection_fault(result);
        } else {
            assert!(matches!(result, Err(Error::IntegrityFailed)));
        }
        // Only the caller's original projection uses the public observer.
        assert_eq!(projections, 1);
        assert_eq!(count(&store, "commands"), 1);
        assert_eq!(count(&store, "events"), 0);
        assert_eq!(count(&store, "projections"), 1);
        assert_eq!(continuity_row_counts(&store), before);
        let rolled_back = observe(&store);
        assert_eq!(
            rolled_back.classification(),
            ExecutionContinuityClassification::FreshComplete
        );
        assert!(rolled_back.transitions().is_empty());
        if private_key.is_some() {
            store
                .lock()
                .unwrap()
                .execute_batch("DROP TRIGGER temp.continuity_private_projection_fault;")
                .unwrap();
        }
        assert_no_private_projection_fault(&store.lock().unwrap());
        // The identical original succeeds once the precise injected fault is
        // removed; an unrelated SQL or recipe failure cannot satisfy the test.
        let saved = store
            .commit(EXECUTION, 0, "crash", &value, &events)
            .unwrap();
        assert!(!saved.duplicate);
        assert_eq!(observe(&store).transitions().len(), 1);
        let c = store.lock().unwrap();
        for command in [
            "crash".to_owned(),
            footprint::command("crash"),
            content_command("crash"),
            receipt_command("crash"),
        ] {
            assert!(original(&c, &command).unwrap().is_some());
        }
    }
}
#[test]
fn lost_commit_ack_recovers_original_p_and_dense_q_once() {
    let (_dir, store) = fixture();
    let value = json!({"generation":1});
    assert!(store
        .commit_observed(EXECUTION, 0, "lost", &value, &[], &[], &[], |p| {
            if p == observation::CommitBoundary::Committed {
                Err(Error::IntegrityFailed)
            } else {
                Ok(())
            }
        })
        .is_err());
    let capture = observe(&store);
    assert_eq!(capture.transitions().len(), 1);
    let before = count(&store, "commands");
    assert!(
        store
            .commit(EXECUTION, 0, "lost", &value, &[])
            .unwrap()
            .duplicate
    );
    assert_eq!(count(&store, "commands"), before);
}
#[test]
fn q_tail_loss_with_surviving_original_refuses_reopen_and_new_mutation() {
    let (dir, store) = fixture();
    store.commit("notes", 0, "one", &json!({}), &[]).unwrap();
    let old_head = store.load_projection(HEAD).unwrap().unwrap();
    let old_inventory: (String,String,String)=store.lock().unwrap().query_row("SELECT origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[HEAD],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    store
        .commit("notes", 1, "two", &json!({"new":true}), &[])
        .unwrap();
    {
        let c = store.lock().unwrap();
        forget_command(&c, &receipt_command("two"));
        c.execute(
            "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
            params![
                old_head.revision,
                serde_json::to_string(&old_head.value).unwrap(),
                HEAD
            ],
        )
        .unwrap();
        c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('projection',?1,?2,?3,?4)",params![HEAD,old_inventory.0,old_inventory.1,old_inventory.2]).unwrap();
    }
    assert!(store.commit("notes", 2, "three", &json!({}), &[]).is_err());
    drop(store);
    assert!(Store::open(dir.path().join("continuity.db"), &KEY).is_err());
}
#[test]
fn retained_inventory_or_commit_only_p_without_q_cannot_become_absence() {
    for commit_only in [false, true] {
        let (_dir, store) = fixture();
        store
            .commit_with_inventory(
                "notes",
                0,
                "original",
                &json!({}),
                &[],
                &[],
                &[],
                &CommitInventory::project(PROJECT, 0),
            )
            .unwrap();
        {
            let c = store.lock().unwrap();
            forget_command(&c, &receipt_command("original"));
            c.execute("DELETE FROM commands WHERE command_id='original'", [])
                .unwrap();
            c.execute("DELETE FROM projections WHERE projection_key!=?1", [ANCHOR])
                .unwrap();
            c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id!=?1",[ANCHOR]).unwrap();
            if commit_only {
                c.execute(
                    "DELETE FROM data_inventory_records WHERE origin_command_id='original'",
                    [],
                )
                .unwrap();
            } else {
                c.execute(
                    "DELETE FROM data_inventory_commits WHERE command_id='original'",
                    [],
                )
                .unwrap();
            }
        }
        let gate = store.dispatch_guard().unwrap();
        assert!(store.observe_execution_continuity(&gate).is_err());
    }
}
#[test]
fn event_only_tail_blocks_even_after_original_and_q_are_removed() {
    let (_dir, store) = fixture();
    store
        .commit(
            "notes",
            0,
            "event-only",
            &json!({}),
            &[NewEvent::new(PROJECT, "retained", json!({}))],
        )
        .unwrap();
    {
        let c = store.lock().unwrap();
        forget_command(&c, "event-only");
        forget_command(&c, &receipt_command("event-only"));
        c.execute("DELETE FROM projections WHERE projection_key!=?1", [ANCHOR])
            .unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    assert!(store.observe_execution_continuity(&gate).is_err());
}
#[test]
fn missing_original_private_content_or_extra_generic_p_never_reports_complete() {
    for target in ["original", "content", "extra"] {
        let (_dir, store) = fixture();
        changed(&store, "start", 0);
        {
            let c = store.lock().unwrap();
            match target {
                "original" => {
                    forget_command(&c, "start");
                }
                "content" => {
                    forget_command(&c, &content_command("start"));
                    c.execute(
                        "DELETE FROM projections WHERE projection_key=?1",
                        [content_key("start")],
                    )
                    .unwrap();
                }
                _ => {
                    c.execute("INSERT INTO projections(projection_key,revision,value_json) VALUES('extra',1,'{}')",[]).unwrap();
                    c.execute("INSERT INTO commands(rowid,command_id,projection_key,request_hash,result_json,projection_json,recorded_at) VALUES(0,'extra','extra',?1,?2,'{}','original')",params!["a".repeat(64),serde_json::to_string(&CommitResult{revision:1,first_sequence:None,last_sequence:None,duplicate:false}).unwrap()]).unwrap();
                }
            }
        }
        let view = observe(&store);
        assert_eq!(
            view.classification(),
            ExecutionContinuityClassification::Unproven
        );
    }
}
#[test]
fn full_original_event_schema_and_bytes_are_bound() {
    for corruption in [
        "UPDATE events SET payload_json='{\"changed\":true}'",
        "UPDATE events SET project_id='wrong-project'",
        "UPDATE events SET recorded_at='changed-time'",
    ] {
        let (_dir, store) = fixture();
        changed(&store, "start", 0);
        store.lock().unwrap().execute_batch(corruption).unwrap();
        let gate = store.dispatch_guard().unwrap();
        assert!(store.observe_execution_continuity(&gate).is_err());
    }
}
#[test]
fn unkeyed_inventory_republication_cannot_forge_q_authentication() {
    let (_dir, store) = fixture();
    store.commit("notes", 0, "first", &json!({}), &[]).unwrap();
    {
        let mut c = store.lock().unwrap();
        let mut value = fixed(&c, HEAD, &receipt_command("first"))
            .unwrap()
            .unwrap()
            .projection;
        value["original"]["primaryKey"] = json!("invented");
        forget_command(&c, &receipt_command("first"));
        c.execute("DELETE FROM projections WHERE projection_key=?1", [HEAD])
            .unwrap();
        let tx = c.transaction().unwrap();
        let inv = inventory();
        let cmd = receipt_command("first");
        PreparedCommit::new_internal(HEAD, 0, &cmd, &value, &[], &[], &[], Some(&inv), 0, false)
            .unwrap()
            .apply(&tx, &KEY, &mut |_| Ok(()))
            .unwrap();
        tx.commit().unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    assert!(store.observe_execution_continuity(&gate).is_err());
}
#[test]
fn sealed_capture_rejects_changed_store_foreign_guard_and_reopen_instance() {
    let (dir, store) = fixture();
    let capture = observe(&store);
    let (_other_dir, other) = fixture();
    let other_gate = other.dispatch_guard().unwrap();
    assert!(store
        .validate_execution_continuity(&other_gate, &capture)
        .is_err());
    drop(other_gate);
    store
        .commit("notes", 0, "advance", &json!({}), &[])
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .validate_execution_continuity(&gate, &capture)
        .is_err());
    drop(gate);
    drop(store);
    let reopened = Store::open(dir.path().join("continuity.db"), &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert!(reopened
        .validate_execution_continuity(&gate, &capture)
        .is_err());
}
#[test]
fn exact_event_inventory_and_outbox_linkage_are_rechecked() {
    let (_dir, store) = fixture();
    store
        .commit_with_inventory(
            "notes",
            0,
            "first",
            &json!({}),
            &[NewEvent::new(PROJECT, "note", json!({}))],
            &[],
            &[],
            &CommitInventory::project(PROJECT, 1),
        )
        .unwrap();
    let capture = observe(&store);
    assert_eq!(
        capture.classification(),
        ExecutionContinuityClassification::FreshComplete
    );
    store.lock().unwrap().execute("UPDATE data_inventory_records SET ownership_json='{\"application\":true,\"projects\":[]}' WHERE record_kind='event'",[]).unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .validate_execution_continuity(&gate, &capture)
        .is_err());
}
#[test]
fn unchanged_and_changed_quotes_include_all_generated_bytes_and_dependencies() {
    let value = json!({"generation":1});
    let p = PreparedCommit::new(EXECUTION, 0, "core", &value, &[], &[], &[], None, 0).unwrap();
    let old =
        PreparedCommit::new_internal(EXECUTION, 0, "core", &value, &[], &[], &[], None, 0, false)
            .unwrap();
    assert!(p.commit_bytes > old.commit_bytes);
    assert_eq!(p.dependent_count(), 3);
    let updates = (0..MAX_DEPENDENT_PROJECTIONS - 1)
        .map(|i| ProjectionUpdate {
            key: format!("dep-{i}"),
            expected_revision: 0,
            value: json!({}),
        })
        .collect::<Vec<_>>();
    let (_dir, store) = fixture();
    assert!(matches!(
        store.commit_with_updates(EXECUTION, 0, "wide", &value, &[], &updates, &[]),
        Err(Error::InvalidInput)
    ));
    assert_eq!(count(&store, "commands"), 1);
}
#[test]
fn generated_receipt_budget_refuses_new_commit_but_recovers_large_legacy_duplicate() {
    let value = json!({"body":"x".repeat(MAX_COMMIT_BYTES-256)});
    let base =
        PreparedCommit::new_internal("notes", 0, "large", &value, &[], &[], &[], None, 0, false)
            .unwrap();
    assert!(base.commit_bytes <= MAX_COMMIT_BYTES);
    let quoted = PreparedCommit::new("notes", 0, "large", &value, &[], &[], &[], None, 0).unwrap();
    assert!(quoted.commit_bytes > MAX_COMMIT_BYTES);
    let (_dir, store) = fixture();
    assert!(matches!(
        store.commit("notes", 0, "large", &value, &[]),
        Err(Error::InvalidInput)
    ));
    assert_eq!(count(&store, "commands"), 1);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let mut c = raw_legacy(&path, 8);
    legacy_commit(&mut c, "notes", "large", &value);
    drop(c);
    let legacy = Store::open(path, &KEY).unwrap();
    let before = count(&legacy, "commands");
    assert!(
        legacy
            .commit("notes", 0, "large", &value, &[])
            .unwrap()
            .duplicate
    );
    assert_eq!(count(&legacy, "commands"), before);
}
#[test]
fn private_snapshot_above_metadata_cap_uses_existing_aggregate_budget() {
    let (_dir, store) = fixture();
    let value = json!({"body":"x".repeat(2*RECORD_BYTES)});
    store
        .commit(EXECUTION, 0, "large-private", &value, &[])
        .unwrap();
    let view = observe(&store);
    assert_eq!(
        view.classification(),
        ExecutionContinuityClassification::FreshComplete
    );
    assert_eq!(
        view.transitions()[0].after_projection().unwrap().value,
        value
    );
    let before = count(&store, "commands");
    let too_large = json!({"body":"x".repeat(MAX_COMMIT_BYTES-1600)});
    assert!(matches!(
        store.commit(EXECUTION, 1, "over-aggregate", &too_large, &[]),
        Err(Error::InvalidInput)
    ));
    assert_eq!(count(&store, "commands"), before);
}

#[test]
fn global_orphan_overflow_refuses_instead_of_clipping() {
    let (_dir, store) = fixture();
    {
        let mut c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        let tx = c.transaction().unwrap();
        for i in 0..=MAX_ORPHANS {
            tx.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('command',?1,'missing',?2,'{}')",params![format!("orphan-{i:05}"),"f".repeat(64)]).unwrap();
        }
        tx.commit().unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    assert!(matches!(
        store.observe_execution_continuity(&gate),
        Err(Error::InvalidInput)
    ));
}
#[test]
fn incremental_original_event_budget_refuses_corrupt_large_range() {
    let (_dir, store) = fixture();
    let events = (0..5)
        .map(|_| NewEvent::new(PROJECT, "small", json!({})))
        .collect::<Vec<_>>();
    store
        .commit("notes", 0, "many", &json!({}), &events)
        .unwrap();
    let payload = serde_json::to_string(&json!({"x":"x".repeat(MAX_COMMIT_BYTES-32)})).unwrap();
    store
        .lock()
        .unwrap()
        .execute("UPDATE events SET payload_json=?1", [payload])
        .unwrap();
    assert!(matches!(
        original(&store.lock().unwrap(), "many"),
        Err(Error::InvalidInput)
    ));
}
#[test]
fn older_encrypted_snapshot_is_history_and_never_revalidates_a_live_capture() {
    let (dir, store) = fixture();
    changed(&store, "before-snapshot", 0);
    let capture = observe(&store);
    let backup = dir.path().join("snapshot.db");
    store.backup_to(&backup).unwrap();
    changed(&store, "later-original", 1);
    let restored = Store::restore_from(&backup, dir.path().join("restored.db"), &KEY).unwrap();
    let gate = restored.dispatch_guard().unwrap();
    assert!(restored
        .validate_execution_continuity(&gate, &capture)
        .is_err());
    let historical = restored.observe_execution_continuity(&gate).unwrap();
    assert_eq!(historical.transitions().len(), 1);
    assert_eq!(historical.execution_projection().unwrap().revision, 1);
    // FreshComplete describes exact retained storage coverage only. The native
    // consumer must still require its original current Core/session epoch.
    assert_eq!(
        historical.classification(),
        ExecutionContinuityClassification::FreshComplete
    );
}
#[test]
fn concurrent_originals_publish_one_dense_transition_for_the_winning_revision() {
    let (_dir, store) = fixture();
    let barrier = std::sync::Barrier::new(3);
    let results = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            store.commit(EXECUTION, 0, "concurrent-a", &json!({"generation":1}), &[])
        });
        let b = scope.spawn(|| {
            barrier.wait();
            store.commit(EXECUTION, 0, "concurrent-b", &json!({"generation":2}), &[])
        });
        barrier.wait();
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(
                r,
                Err(Error::RevisionConflict {
                    expected: 0,
                    actual: 1
                })
            ))
            .count(),
        1
    );
    let view = observe(&store);
    assert_eq!(
        view.classification(),
        ExecutionContinuityClassification::FreshComplete
    );
    assert_eq!(view.transitions().len(), 1);
    assert_eq!(view.transitions()[0].sequence(), 1);
}
#[test]
fn private_quote_covers_actual_serialized_receipts_without_altering_original_hash() {
    let (_dir, store) = fixture();
    let value = json!({"generation":1,"root":"/private/native/a"});
    let prepared =
        PreparedCommit::new(EXECUTION, 0, "quote", &value, &[], &[], &[], None, 0).unwrap();
    let original_bytes =
        PreparedCommit::new_internal(EXECUTION, 0, "quote", &value, &[], &[], &[], None, 0, false)
            .unwrap()
            .commit_bytes;
    store.commit(EXECUTION, 0, "quote", &value, &[]).unwrap();
    let c = store.lock().unwrap();
    let q = original(&c, &receipt_command("quote")).unwrap().unwrap();
    let source = original(&c, &content_command("quote")).unwrap().unwrap();
    let q_bytes = private_cost(
        HEAD,
        0,
        &q.command,
        &serde_json::from_str(&q.projection_json).unwrap(),
    )
    .unwrap();
    let source_bytes = private_cost(
        &source.key,
        0,
        &source.command,
        &serde_json::from_str(&source.projection_json).unwrap(),
    )
    .unwrap();
    let footprint = original(&c, &footprint::command("quote")).unwrap().unwrap();
    let footprint_bytes = private_cost(
        &footprint.key,
        0,
        &footprint.command,
        &serde_json::from_str(&footprint.projection_json).unwrap(),
    )
    .unwrap();
    assert!(prepared.commit_bytes >= original_bytes + q_bytes + source_bytes + footprint_bytes);
}
#[test]
fn multi_original_transaction_cannot_publish_partial_continuity() {
    let (_dir, store) = fixture();
    let before = continuity_row_counts(&store);
    {
        let mut c = store.lock().unwrap();
        let tx = c.transaction().unwrap();
        let value = json!({});
        let first =
            PreparedCommit::new("first", 0, "batch-first", &value, &[], &[], &[], None, 0).unwrap();
        first.apply(&tx, &KEY, &mut |_| Ok(())).unwrap();
        let second =
            PreparedCommit::new("second", 0, "batch-second", &value, &[], &[], &[], None, 0)
                .unwrap();
        // Fail the second original's actual Q upsert, after the first complete
        // P/private/Q chain and the second P/footprint have already been staged.
        install_private_projection_fault(&tx, HEAD);
        let mut staged = 0;
        assert_private_projection_fault(second.apply(&tx, &KEY, &mut |point| {
            if point == observation::CommitBoundary::ProjectionStaged {
                staged += 1;
            }
            Ok(())
        }));
        assert_eq!(staged, 1);
        for command in [
            "batch-first".to_owned(),
            receipt_command("batch-first"),
            "batch-second".to_owned(),
            footprint::command("batch-second"),
        ] {
            assert!(original(&tx, &command).unwrap().is_some());
        }
        assert!(original(&tx, &receipt_command("batch-second"))
            .unwrap()
            .is_none());
        // Dropping the one caller-owned transaction rolls back both original P
        // records and all Q/source records, including the earlier successful P.
    }
    assert_eq!(count(&store, "commands"), 1);
    assert_eq!(continuity_row_counts(&store), before);
    assert!(observe(&store).transitions().is_empty());
    assert_no_private_projection_fault(&store.lock().unwrap());
    // The transaction-scoped trigger also rolls back. The same two originals
    // can now be committed together without manufacturing a fresh identity.
    {
        let mut c = store.lock().unwrap();
        let tx = c.transaction().unwrap();
        let value = json!({});
        for (key, command) in [("first", "batch-first"), ("second", "batch-second")] {
            let prepared =
                PreparedCommit::new(key, 0, command, &value, &[], &[], &[], None, 0).unwrap();
            assert!(
                !prepared
                    .apply(&tx, &KEY, &mut |_| Ok(()))
                    .unwrap()
                    .duplicate
            );
        }
        tx.commit().unwrap();
    }
    assert_eq!(observe(&store).transitions().len(), 2);
}
#[test]
fn occupied_q_and_legacy_orphan_commitments_survive_loss_of_original_locators() {
    let (_dir, store) = fixture();
    store
        .commit("note", 0, "occupied", &json!({}), &[])
        .unwrap();
    {
        let c = store.lock().unwrap();
        forget_command(&c, "occupied");
        c.execute("DELETE FROM projections WHERE projection_key='note'", [])
            .unwrap();
    }
    assert!(store
        .commit("note", 0, "occupied", &json!({}), &[])
        .is_err());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let c = raw_legacy(&path, 8);
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('command','old-orphan','old-orphan',?1,'{}')",["f".repeat(64)]).unwrap();
    drop(c);
    let migrated = Store::open(path, &KEY).unwrap();
    migrated.lock().unwrap().execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='old-orphan'",[]).unwrap();
    assert!(migrated
        .commit("note", 0, "old-orphan", &json!({}), &[])
        .is_err());
    // One protected baseline leaf plus its independently authenticated anchor.
    assert_eq!(count(&migrated, "commands"), 2);
    let c = migrated.lock().unwrap();
    let baseline = anchor(&c, &KEY).unwrap().0;
    assert_eq!(
        baseline.legacy_membership.lookup(&c, "old-orphan").unwrap(),
        Some(None)
    );
    assert!(fixed(&c, ANCHOR, ANCHOR_COMMAND).unwrap().is_some());
}

fn retry_changed(store: &Store, command: &str, revision: u64) -> Result<CommitResult> {
    store.commit(
        EXECUTION,
        revision,
        command,
        &json!({"generation":revision+1,"privateRoot":"/private/native/worktree"}),
        &[NewEvent::new(
            PROJECT,
            "executionChanged",
            json!({"revision":revision+1}),
        )],
    )
}
#[test]
fn original_duplicate_refuses_missing_or_corrupt_q_without_any_writes() {
    for remove_all in [false, true] {
        let (_dir, store) = fixture();
        changed(&store, "original", 0);
        let command = receipt_command("original");
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if remove_all {
                forget_command(&c, &command);
            } else {
                c.execute(
                    "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
                    [&command],
                )
                .unwrap();
            }
        }
        let before = (
            count(&store, "commands"),
            count(&store, "events"),
            count(&store, "projections"),
        );
        assert!(retry_changed(&store, "original", 0).is_err());
        assert_eq!(
            before,
            (
                count(&store, "commands"),
                count(&store, "events"),
                count(&store, "projections")
            )
        );
    }
}
#[test]
fn original_duplicate_authenticates_private_source_and_unchanged_absence() {
    for missing in [false, true] {
        let (_dir, store) = fixture();
        changed(&store, "original", 0);
        {
            let c = store.lock().unwrap();
            if missing {
                forget_command(&c, &content_command("original"));
            } else {
                c.execute(
                    "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                    [content_key("original")],
                )
                .unwrap();
            }
        }
        let before = count(&store, "commands");
        assert!(retry_changed(&store, "original", 0).is_err());
        assert_eq!(count(&store, "commands"), before);
    }
    let (_dir, store) = fixture();
    store
        .commit("notes", 0, "unchanged", &json!({"n":1}), &[])
        .unwrap();
    let c = store.lock().unwrap();
    c.execute(
        "INSERT INTO projections(projection_key,revision,value_json) VALUES(?1,1,'{}')",
        [content_key("unchanged")],
    )
    .unwrap();
    drop(c);
    assert!(store
        .commit("notes", 0, "unchanged", &json!({"n":1}), &[])
        .is_err());
}
#[test]
fn original_duplicate_remains_historical_after_later_execution_transition() {
    let (_dir, store) = fixture();
    let first = changed(&store, "first", 0);
    changed(&store, "later", 1);
    let current = store.load_projection(EXECUTION).unwrap();
    let before = count(&store, "commands");
    let receipt = retry_changed(&store, "first", 0).unwrap();
    assert!(receipt.duplicate);
    assert_eq!(receipt.revision, first.revision);
    assert_eq!(store.load_projection(EXECUTION).unwrap(), current);
    assert_eq!(count(&store, "commands"), before);
}
#[test]
fn legacy_duplicate_requires_exact_paged_baseline_membership_and_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let mut c = raw_legacy(&path, 8);
    legacy_commit(&mut c, "notes", "before", &json!({"n":1}));
    drop(c);
    let store = Store::open(&path, &KEY).unwrap();
    let before = count(&store, "commands");
    assert!(
        store
            .commit("notes", 0, "before", &json!({"n":1}), &[])
            .unwrap()
            .duplicate
    );
    assert_eq!(count(&store, "commands"), before);
    // A new post-anchor original cannot masquerade as historical by losing Q.
    store
        .commit("notes", 1, "after", &json!({"n":2}), &[])
        .unwrap();
    forget_command(&store.lock().unwrap(), &receipt_command("after"));
    assert!(store
        .commit("notes", 1, "after", &json!({"n":2}), &[])
        .is_err());
    // Original result changes are rejected even with the same input fingerprint.
    store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET recorded_at='changed' WHERE command_id='before'",
            [],
        )
        .unwrap();
    assert!(store
        .commit("notes", 0, "before", &json!({"n":1}), &[])
        .is_err());
}
#[test]
fn baseline_missing_page_or_replaced_anchor_never_means_absent() {
    for erase_page in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        let mut c = raw_legacy(&path, 8);
        legacy_commit(&mut c, "notes", "before", &json!({"n":1}));
        drop(c);
        let store = Store::open(&path, &KEY).unwrap();
        let c = store.lock().unwrap();
        if erase_page {
            let page:String=c.query_row("SELECT command_id FROM commands WHERE command_id LIKE 'execution-continuity:baseline:v1:%'",[],|r|r.get(0)).unwrap();
            forget_command(&c, &page);
        } else {
            c.execute(
                "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                [ANCHOR],
            )
            .unwrap();
        }
        drop(c);
        let before = count(&store, "commands");
        assert!(store
            .commit("notes", 0, "before", &json!({"n":1}), &[])
            .is_err());
        assert!(store.commit("new", 0, "new", &json!({}), &[]).is_err());
        assert_eq!(count(&store, "commands"), before);
    }
}
#[test]
fn legacy_baseline_pages_preserve_more_than_4096_originals_without_lifetime_migration_cap() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let mut c = raw_legacy(&path, 8);
    let tx = c.transaction().unwrap();
    for i in 0..4097 {
        let name = format!("note-{i:05}");
        let value = json!({"n":i});
        let write =
            PreparedCommit::new_internal(&name, 0, &name, &value, &[], &[], &[], None, 0, false)
                .unwrap();
        write.apply(&tx, &KEY, &mut |_| Ok(())).unwrap();
    }
    tx.commit().unwrap();
    drop(c);
    let store = Store::open(&path, &KEY).unwrap();
    for i in [0, 63, 64, 4095, 4096] {
        let name = format!("note-{i:05}");
        assert!(
            store
                .commit(&name, 0, &name, &json!({"n":i}), &[])
                .unwrap()
                .duplicate
        );
    }
    let manifest = anchor(&store.lock().unwrap(), &KEY).unwrap().0;
    assert_eq!(manifest.kind, ExecutionContinuityAnchorKind::LegacyUnproven);
    assert!(manifest
        .legacy_membership
        .lookup(&store.lock().unwrap(), "never-used")
        .unwrap()
        .is_none());
}
#[test]
fn baseline_bodyless_membership_remains_occupied_after_locator_loss() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let c = raw_legacy(&path, 8);
    // Deliberately manufacture an orphan; normal FK-enforced writes prohibit it.
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('command','bodyless','bodyless',?1,'{}')",["a".repeat(64)]).unwrap();
    drop(c);
    let store = Store::open(&path, &KEY).unwrap();
    store.lock().unwrap().execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='bodyless'",[]).unwrap();
    let before = count(&store, "commands");
    assert!(store.commit("new", 0, "bodyless", &json!({}), &[]).is_err());
    assert_eq!(count(&store, "commands"), before);
}

#[path = "execution_receipts_footprint_tests.rs"]
mod footprint_tests;
