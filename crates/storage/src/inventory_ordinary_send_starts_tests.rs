//! Disposable encrypted Store snapshots; synthetic records exercise capture,
//! not provider qualification, live ownership or all-original continuity.
use super::*;
const KEY: [u8; 32] = [126; 32];
const PROJECT: &str = "00000000-0000-4000-8000-000000000061";
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("send.db"), &KEY).unwrap();
        Self { dir, store }
    }
    fn save(&self, id: Uuid, revision: u64) {
        let value = serde_json::json!({"revision":revision,"request":id});
        let mut inventory = CommitInventory::project(PROJECT, 1);
        inventory.primary.ownership.application = true;
        inventory.command.ownership.application = true;
        inventory.events[0].ownership.application = true;
        self.store
            .commit_with_inventory(
                &format!("{SEND_PRIMARY}{id}"),
                revision - 1,
                &format!("{SEND_COMMAND}{id}:{revision}"),
                &value,
                &[NewEvent::new(
                    format!("{SEND_COMMAND}{id}"),
                    SEND_EVENTS[(revision - 1) as usize],
                    value.clone(),
                )],
                &[],
                &[],
                &inventory,
            )
            .unwrap();
    }
    fn capture(&self) -> OrdinarySendStartObservation {
        let gate = self.store.dispatch_guard().unwrap();
        self.store.observe_ordinary_send_starts(&gate).unwrap()
    }
    fn corrupt(&self, sql: &str) {
        let c = self.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute_batch(sql).unwrap();
    }
    fn reopen(self) -> Self {
        let Self { dir, store } = self;
        drop(store);
        let store = Store::open(dir.path().join("send.db"), &KEY).unwrap();
        Self { dir, store }
    }
}
#[test]
fn complete_fixed_family_exposes_exact_schema1_events_and_revalidates() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    for revision in 1..=4 {
        f.save(id, revision);
    }
    let observed = f.capture();
    assert_eq!(observed.families().len(), 1);
    let family = &observed.families()[0];
    assert!(family.retained_family_complete());
    assert_eq!(family.commands().len(), 4);
    assert_eq!(family.latest().unwrap().result.revision, 4);
    for (n, command) in family.commands().iter().enumerate() {
        assert_eq!(command.proof().result.revision, n as u64 + 1);
        assert_eq!(command.events().len(), 1);
        assert_eq!(command.events()[0].schema_version(), 1);
        assert_eq!(command.events()[0].event(), observed.events()[n].event());
        assert_eq!(command.events()[0].ownership().unwrap().projects, [PROJECT]);
        assert!(command.events()[0].ownership().unwrap().application);
    }
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .validate_ordinary_send_starts(&gate, &observed)
        .unwrap();
}
#[test]
fn named_parent_only_survivors_never_become_an_empty_domain_after_reopen() {
    for survivor in [
        "primary",
        "projection-inventory",
        "command",
        "command-inventory",
        "commit",
    ] {
        let f = Fixture::new();
        let id = Uuid::new_v4();
        f.save(id, 1);
        // Preserve independent protected continuity metadata: corrupt only this
        // fixed original, so keyed open cannot fail for an unrelated anchor.
        f.corrupt(&format!("DELETE FROM outbox WHERE event_sequence IN (SELECT sequence FROM events WHERE project_id='{SEND_COMMAND}{id}');DELETE FROM events WHERE project_id='{SEND_COMMAND}{id}';"));
        if survivor != "primary" {
            f.corrupt(&format!(
                "DELETE FROM projections WHERE projection_key='{SEND_PRIMARY}{id}';"
            ));
        }
        if survivor != "projection-inventory" {
            f.corrupt(&format!("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='{SEND_PRIMARY}{id}';"));
        }
        if survivor != "command" {
            f.corrupt(&format!(
                "DELETE FROM commands WHERE command_id='{SEND_COMMAND}{id}:1';"
            ));
        }
        if survivor != "command-inventory" {
            f.corrupt(&format!("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='{SEND_COMMAND}{id}:1';"));
        }
        if survivor != "commit" {
            f.corrupt(&format!(
                "DELETE FROM data_inventory_commits WHERE command_id='{SEND_COMMAND}{id}:1';"
            ));
        }
        f.corrupt(&format!("DELETE FROM data_inventory_records WHERE record_kind='event' AND origin_command_id='{SEND_COMMAND}{id}:1';"));
        let f = f.reopen();
        let observed = f.capture();
        assert_eq!(observed.families().len(), 1, "{survivor}");
        assert_eq!(observed.families()[0].key(), format!("{SEND_PRIMARY}{id}"));
        assert!(!observed.families()[0].retained_family_complete());
        assert!(observed.families()[0].latest().is_none());
    }
}
#[test]
fn event_only_stream_and_kind_survivors_remain_explicit_unproven_candidates() {
    for variant in 0..3 {
        let f = Fixture::new();
        let id = Uuid::new_v4();
        f.save(id, 1);
        f.corrupt(&format!("DELETE FROM commands WHERE command_id='{SEND_COMMAND}{id}:1';DELETE FROM projections WHERE projection_key='{SEND_PRIMARY}{id}';DELETE FROM data_inventory_commits WHERE command_id='{SEND_COMMAND}{id}:1';DELETE FROM data_inventory_records WHERE origin_command_id='{SEND_COMMAND}{id}:1';"));
        if variant == 1 {
            f.corrupt(&format!("UPDATE events SET project_id='foreign-stream' WHERE project_id='{SEND_COMMAND}{id}';"));
        }
        if variant == 2 {
            f.corrupt(&format!(
                "UPDATE events SET kind='unknownSendEvent' WHERE project_id='{SEND_COMMAND}{id}';"
            ));
        }
        let observed = f.capture();
        assert_eq!(observed.events().len(), 1);
        assert!(!observed.families().is_empty());
        assert!(observed
            .families()
            .iter()
            .all(|f| !f.retained_family_complete()));
    }
}
#[test]
fn missing_middle_receipt_event_or_current_head_cannot_complete_family() {
    for variant in 0..3 {
        let f = Fixture::new();
        let id = Uuid::new_v4();
        for revision in 1..=4 {
            f.save(id, revision);
        }
        match variant {
            0 => f.corrupt(&format!(
                "DELETE FROM commands WHERE command_id='{SEND_COMMAND}{id}:2';"
            )),
            1 => f.corrupt(&format!("DELETE FROM events WHERE sequence=(SELECT min(sequence) FROM events WHERE project_id='{SEND_COMMAND}{id}');")),
            _ => f.corrupt(&format!("DELETE FROM projections WHERE projection_key='{SEND_PRIMARY}{id}';")),
        }
        let observed = f.capture();
        assert!(!observed.families()[0].retained_family_complete());
        assert!(observed.families()[0].latest().is_none());
    }
}
#[test]
fn schema_version_is_explicit_and_mutation_invalidates_original_capture() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    f.save(id, 1);
    let observed = f.capture();
    f.corrupt(&format!("PRAGMA ignore_check_constraints=ON;UPDATE events SET schema_version=2 WHERE project_id='{SEND_COMMAND}{id}';"));
    let next = f.capture();
    assert_eq!(next.events()[0].schema_version(), 2);
    assert!(!next.families()[0].retained_family_complete());
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .validate_ordinary_send_starts(&gate, &observed)
        .is_err());
}
#[test]
fn wrong_namespace_malformed_revision_and_orphan_future_original_never_hide() {
    for tail in ["bogus", "2", "05"] {
        let f = Fixture::new();
        let id = Uuid::new_v4();
        f.save(id, 1);
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json)VALUES('command',?1,?1,?2,?3)",params![format!("{SEND_COMMAND}{id}:{tail}"),"a".repeat(64),"{\"application\":true,\"projects\":[]}"]).unwrap();
        drop(c);
        let observed = f.capture();
        assert!(!observed.families()[0].retained_family_complete());
    }
    let f = Fixture::new();
    let c = f.store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json)VALUES('command',?1,?1,?2,?3)",params![format!("{SEND_COMMAND}not-a-request:1"),"a".repeat(64),"{\"application\":true,\"projects\":[]}"]).unwrap();
    drop(c);
    let observed = f.capture();
    assert_eq!(observed.families().len(), 1);
    assert!(observed.families()[0].key().contains("unrecognized"));
}
#[test]
fn full_snapshot_detects_new_start_or_reopened_store_without_reconstructing_capsule() {
    let f = Fixture::new();
    let old = f.capture();
    f.save(Uuid::new_v4(), 1);
    {
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f.store.validate_ordinary_send_starts(&gate, &old).is_err());
    }
    let current = f.capture();
    let f = f.reopen();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .validate_ordinary_send_starts(&gate, &current)
        .is_err());
}
#[test]
fn coherent_mutable_head_rollback_does_not_override_later_retained_original() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    f.save(id, 1);
    let (revision, value, hash, owner, origin) = {
        let c = f.store.lock().unwrap();
        c.query_row("SELECT p.revision,p.value_json,i.content_hash,i.ownership_json,i.origin_command_id FROM projections p JOIN data_inventory_records i ON i.record_kind='projection' AND i.record_id=p.projection_key WHERE p.projection_key=?1",[format!("{SEND_PRIMARY}{id}")],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?))).unwrap()
    };
    f.save(id, 2);
    {
        let c = f.store.lock().unwrap();
        c.execute(
            "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
            params![revision, value, format!("{SEND_PRIMARY}{id}")],
        )
        .unwrap();
        c.execute("UPDATE data_inventory_records SET content_hash=?1,ownership_json=?2,origin_command_id=?3 WHERE record_kind='projection' AND record_id=?4",params![hash,owner,origin,format!("{SEND_PRIMARY}{id}")]).unwrap();
    }
    assert!(!f.capture().families()[0].retained_family_complete());
}
#[test]
fn foreign_primary_command_and_sixth_stage_refuse_fixed_shape() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    f.save(id, 1);
    f.store
        .commit_with_inventory(
            &format!("{SEND_PRIMARY}{id}"),
            1,
            "foreign-original",
            &serde_json::json!({"revision":2}),
            &[],
            &[],
            &[],
            &CommitInventory::project(PROJECT, 0),
        )
        .unwrap();
    assert!(!f.capture().families()[0].retained_family_complete());
    let f = Fixture::new();
    let id = Uuid::new_v4();
    for revision in 1..=5 {
        f.save(id, revision);
    }
    let c = f.store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json)VALUES('command',?1,?1,?2,?3)",params![format!("{SEND_COMMAND}{id}:6"),"a".repeat(64),"{\"application\":true,\"projects\":[]}"]).unwrap();
    drop(c);
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f.store.observe_ordinary_send_starts(&gate).is_err());
    assert!(f.store.observe_ordinary_send_start(&gate, id).is_err());
}
#[test]
fn candidate_limit_refuses_4097_without_clipping_and_seeks_use_indexes() {
    let f = Fixture::new();
    {
        let mut c = f.store.lock().unwrap();
        let tx = c.transaction().unwrap();
        for n in 1..=MAX_STARTS + 1 {
            tx.execute(
                "INSERT INTO projections(projection_key,revision,value_json) VALUES(?1,1,'{}')",
                [format!("{SEND_PRIMARY}{}", Uuid::from_u128(n as u128))],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        for query in KEY_QUERIES.into_iter().chain(COMMAND_QUERIES) {
            let sql = format!("EXPLAIN QUERY PLAN {query}");
            let rows = c
                .prepare(&sql)
                .unwrap()
                .query_map(params![SEND_PRIMARY, end(SEND_PRIMARY), ""], |r| {
                    r.get::<_, String>(3)
                })
                .unwrap()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap();
            assert!(rows.iter().any(|line| line.contains("SEARCH")), "{rows:?}");
            assert!(!rows.iter().any(|line| line.contains("SCAN")), "{rows:?}");
        }
        assert!(discover(&c, &mut ReadBudget::new()).is_err());
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [format!(
                "{SEND_PRIMARY}{}",
                Uuid::from_u128((MAX_STARTS + 1) as u128)
            )],
        )
        .unwrap();
        assert_eq!(
            discover(&c, &mut ReadBudget::new()).unwrap().keys.len(),
            MAX_STARTS
        );
    }
}
#[test]
fn missing_or_partial_event_kind_index_cannot_produce_an_empty_capture() {
    for ddl in [
        "",
        "CREATE INDEX events_kind_sequence ON events(kind,sequence) WHERE kind='other'",
    ] {
        let f = Fixture::new();
        f.corrupt("DROP INDEX events_kind_sequence;");
        if !ddl.is_empty() {
            f.corrupt(ddl);
        }
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f.store.observe_ordinary_send_starts(&gate).is_err());
    }
}

#[test]
fn fifth_startup_original_has_schema1_and_exact_bounded_family_capture() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    for revision in 1..=5 {
        f.save(id, revision);
    }
    let gate = f.store.dispatch_guard().unwrap();
    let family = f.store.observe_ordinary_send_start(&gate, id).unwrap();
    assert!(family.retained_family_complete());
    assert_eq!(family.commands().len(), 5);
    let fifth = &family.commands()[4];
    assert_eq!(fifth.events()[0].schema_version(), 1);
    assert_eq!(
        fifth.events()[0].event().kind,
        "ordinarySendProviderStartupClaimedV1"
    );
    assert_eq!(fifth.proof().result.revision, 5);
}
#[test]
fn bodyless_fifth_parent_is_incomplete_in_exact_and_global_captures() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    for revision in 1..=5 {
        f.save(id, revision);
    }
    f.corrupt(&format!(
        "DELETE FROM commands WHERE command_id='{SEND_COMMAND}{id}:5';"
    ));
    let gate = f.store.dispatch_guard().unwrap();
    let family = f.store.observe_ordinary_send_start(&gate, id).unwrap();
    assert!(!family.retained_family_complete());
    let global = f.store.observe_ordinary_send_starts(&gate).unwrap();
    assert_eq!(global.families().len(), 1);
    assert!(!global.families()[0].retained_family_complete());
}
