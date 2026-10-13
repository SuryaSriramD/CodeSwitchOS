use super::*;
use serde_json::json;
const KEY: [u8; 32] = [237; 32];
fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("lifecycle.db"), &KEY).unwrap();
    unrelated(&store, CORE, "lifecycle-core");
    (dir, store)
}
fn key(project: Uuid) -> String {
    NativeNamespaceSelection::ProjectLifecycle { project }
        .selected()
        .unwrap()
}
fn body(project: Uuid, generation: u64, state: &str) -> Value {
    json!({"schema_version":1,"project_id":project,"generation":generation,"state":state})
}
fn unrelated(store: &Store, name: &str, original: &str) -> CommitResult {
    store
        .commit_with_inventory(
            name,
            0,
            original,
            &json!({"generation":1}),
            &[],
            &[],
            &[],
            &CommitInventory {
                primary: app(),
                command: app(),
                events: vec![],
                companions: Default::default(),
            },
        )
        .unwrap()
}
fn write(store: &Store, project: Uuid, before: u64, original: &str, state: &str) -> CommitResult {
    store
        .commit_with_inventory(
            &key(project),
            before,
            original,
            &body(project, before + 1, state),
            &[],
            &[],
            &[],
            &CommitInventory::project(&project.to_string(), 0),
        )
        .unwrap()
}
fn inspect(store: &Store, project: Uuid) -> NativeProjectLifecycleInspection {
    let gate = store.dispatch_guard().unwrap();
    let mut owner = store
        .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, project)
        .unwrap();
    for _ in 0..2000 {
        if owner.progress().complete {
            return owner;
        }
        store
            .advance_native_project_lifecycle_inspection_with_dispatch(&gate, &mut owner)
            .unwrap();
    }
    panic!(
        "bounded lifecycle fixture did not complete: {:?}",
        owner.progress()
    );
}
fn read(store: &Store, project: Uuid) -> Result<NativeProjectLifecycleRead> {
    let gate = store.dispatch_guard()?;
    store.read_native_project_lifecycle_with_dispatch(&gate, project)
}
fn counts(store: &Store) -> Vec<u64> {
    let c = store.lock().unwrap();
    [
        "commands",
        "projections",
        "events",
        "outbox",
        "event_search",
        "data_inventory_commits",
        "data_inventory_records",
        "data_inventory_references",
    ]
    .into_iter()
    .map(|table| {
        c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    })
    .collect()
}
fn refuse_full_inspection(store: &Store, project: Uuid) {
    let before = counts(store);
    let gate = store.dispatch_guard().unwrap();
    match store.prepare_native_project_lifecycle_inspection_with_dispatch(&gate, project) {
        Err(Error::IntegrityFailed | Error::RequestClaimArchiveUnavailable) => {}
        Err(error) => panic!("unexpected lifecycle refusal: {error:?}"),
        Ok(mut owner) => {
            assert!(!owner.progress().complete);
            let mut refused = false;
            for _ in 0..2000 {
                match store
                    .advance_native_project_lifecycle_inspection_with_dispatch(&gate, &mut owner)
                {
                    Err(Error::IntegrityFailed) => {
                        refused = true;
                        break;
                    }
                    Err(error) => panic!("unexpected lifecycle advance refusal: {error:?}"),
                    Ok(progress) => assert!(!progress.complete, "damaged lifecycle became proven"),
                }
            }
            assert!(refused, "damaged full cut did not refuse");
            assert!(owner.progress().interrupted);
            assert!(store
                .advance_native_project_lifecycle_inspection_with_dispatch(&gate, &mut owner)
                .is_err());
        }
    }
    assert!(store
        .read_native_project_lifecycle_with_dispatch(&gate, project)
        .is_err());
    assert_eq!(counts(store), before);
}
#[test]
fn actual_complete_absence_is_read_only_scoped_and_never_generic_initialization() {
    let (dir, store) = fixture();
    let project = Uuid::new_v4();
    let selection = NativeNamespaceSelection::ProjectLifecycle { project };
    assert!(matches!(
        read(&store, project),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    // Existing generic None remains observation only, not the typed absence.
    assert!(store
        .read_native_namespace_current(selection.clone())
        .unwrap()
        .is_none());
    assert!(read(&store, project).is_err());
    let before = counts(&store);
    let owner = inspect(&store, project);
    assert!(owner.progress().original_records > 0 && owner.progress().physical_rows > 0);
    let observed = read(&store, project).unwrap();
    assert_eq!(observed.project(), project);
    assert!(observed.proven_absent());
    assert_eq!(
        (observed.revision(), observed.generation(), observed.state()),
        (0, 0, NativeProjectLifecycleState::Active)
    );
    assert!(read(&store, Uuid::new_v4()).is_err());
    let gate = store.dispatch_guard().unwrap();
    assert_eq!(
        store
            .read_native_project_lifecycle_owner_with_dispatch(&gate, &owner)
            .unwrap(),
        observed
    );
    assert!(matches!(
        store.begin_native_namespace_census_with_dispatch(&gate, selection.clone(), Uuid::new_v4()),
        Err(Error::InvalidInput)
    ));
    assert!(matches!(
        store.read_native_namespace_initialization_with_dispatch(&gate, selection, Uuid::new_v4()),
        Err(Error::InvalidInput)
    ));
    assert!(store
        .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, Uuid::nil())
        .is_err());
    assert_eq!(counts(&store), before);
    drop(gate);
    let cold = Store::open(dir.path().join("lifecycle.db"), &KEY).unwrap();
    assert!(read(&cold, project).is_err());
    let gate = cold.dispatch_guard().unwrap();
    assert!(matches!(
        cold.read_native_project_lifecycle_owner_with_dispatch(&gate, &owner),
        Err(Error::InvalidInput)
    ));
    assert!(matches!(
        store.read_native_project_lifecycle_with_dispatch(&gate, project),
        Err(Error::DispatchGuardMismatch)
    ));
    drop(gate);
    inspect(&cold, project);
    assert!(read(&cold, project).unwrap().proven_absent());
    assert_eq!(counts(&cold), before);
}
#[test]
fn positive_states_keep_exact_owner_identity_and_original_history_across_cold_reads() {
    let (dir, store) = fixture();
    let project = Uuid::new_v4();
    write(&store, project, 0, "lifecycle-active", "active");
    let first = store
        .load_command_evidence(&key(project), "lifecycle-active")
        .unwrap()
        .unwrap();
    assert!(read(&store, project).is_err());
    let owner = inspect(&store, project);
    assert_eq!(
        read(&store, project).unwrap().state(),
        NativeProjectLifecycleState::Active
    );
    write(&store, project, 1, "lifecycle-deleting", "deleting");
    let deleting = read(&store, project).unwrap();
    assert!(!deleting.proven_absent());
    assert_eq!(
        (deleting.revision(), deleting.generation(), deleting.state()),
        (2, 2, NativeProjectLifecycleState::Deleting)
    );
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .read_native_project_lifecycle_owner_with_dispatch(&gate, &owner)
        .is_err());
    drop(gate);
    write(&store, project, 2, "lifecycle-deleted", "deleted");
    let before = counts(&store);
    drop(store);
    let cold = Store::open(dir.path().join("lifecycle.db"), &KEY).unwrap();
    assert!(read(&cold, project).is_err());
    inspect(&cold, project);
    assert_eq!(
        read(&cold, project).unwrap().state(),
        NativeProjectLifecycleState::Deleted
    );
    assert_eq!(
        cold.load_command_evidence(&key(project), "lifecycle-active")
            .unwrap()
            .unwrap(),
        first
    );
    assert_eq!(counts(&cold), before);
}
fn remove_public_original(store: &Store, original: &str) {
    let c = store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute(
        "DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",
        [original],
    )
    .unwrap();
    c.execute(
        "DELETE FROM data_inventory_commits WHERE command_id=?1",
        [original],
    )
    .unwrap();
    assert_eq!(
        c.execute("DELETE FROM commands WHERE command_id=?1", [original])
            .unwrap(),
        1
    );
}
fn assert_private_survives(store: &Store, original: &str) {
    let c = store.lock().unwrap();
    for prefix in [
        "execution-continuity:receipt:v1:",
        "execution-continuity:footprint:v1:",
    ] {
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM commands WHERE command_id=?1",
                [format!("{prefix}{}", hash(original.as_bytes()))],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
            1
        );
    }
}
#[test]
fn old_valid_active_head_cannot_hide_deleting_with_or_without_public_successor() {
    for remove in [false, true] {
        let (dir, store) = fixture();
        let project = Uuid::new_v4();
        let selected = key(project);
        write(&store, project, 0, "old-active", "active");
        let saved:(u64,String,String,String,String)=store.lock().unwrap().query_row("SELECT p.revision,p.value_json,i.origin_command_id,i.content_hash,i.ownership_json FROM projections p JOIN data_inventory_records i ON i.record_kind='projection' AND i.record_id=p.projection_key WHERE p.projection_key=?1",[&selected],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
        let original = store
            .load_command_evidence(&selected, "old-active")
            .unwrap()
            .unwrap();
        inspect(&store, project);
        write(&store, project, 1, "new-deleting", "deleting");
        unrelated(&store, "after-delete", "after-delete");
        {
            let c = store.lock().unwrap();
            assert_eq!(
                c.execute(
                    "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
                    params![saved.0, saved.1, selected]
                )
                .unwrap(),
                1
            );
            assert_eq!(c.execute("UPDATE data_inventory_records SET origin_command_id=?1,content_hash=?2,ownership_json=?3 WHERE record_kind='projection' AND record_id=?4",params![saved.2,saved.3,saved.4,selected]).unwrap(),1);
        }
        if remove {
            remove_public_original(&store, "new-deleting");
        }
        assert_private_survives(&store, "new-deleting");
        assert_eq!(
            store
                .load_command_evidence(&selected, "old-active")
                .unwrap()
                .unwrap(),
            original
        );
        refuse_full_inspection(&store, project);
        let before = counts(&store);
        // Cold Store opening and cold proof are independent refusal layers.
        drop(store);
        match Store::open(dir.path().join("lifecycle.db"), &KEY) {
            Ok(cold) => {
                refuse_full_inspection(&cold, project);
                assert_eq!(counts(&cold), before);
            }
            Err(Error::IntegrityFailed) => {}
            Err(error) => panic!("unexpected cold refusal: {error:?}"),
        }
    }
}
#[test]
fn missing_all_public_lifecycle_locators_never_becomes_absence() {
    let (_dir, store) = fixture();
    let project = Uuid::new_v4();
    let selected = key(project);
    write(&store, project, 0, "hidden-deleted", "deleted");
    unrelated(&store, "after-hidden", "after-hidden");
    remove_public_original(&store, "hidden-deleted");
    {
        let c = store.lock().unwrap();
        assert_eq!(
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [&selected]
            )
            .unwrap(),
            1
        );
        assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[&selected]).unwrap(),1);
    }
    assert!(store.load_projection(&selected).unwrap().is_none());
    assert!(store.latest_command_id(&selected).unwrap().is_none());
    assert_private_survives(&store, "hidden-deleted");
    refuse_full_inspection(&store, project);
}
#[test]
fn only_exact_known_native_suffix_preserves_absence_selected_write_drops_it() {
    let (_dir, store) = fixture();
    let project = Uuid::new_v4();
    let selected = key(project);
    let owner = inspect(&store, project);
    unrelated(&store, "unrelated", "unrelated");
    assert!(read(&store, project).unwrap().proven_absent());
    assert!(unrelated(&store, "unrelated", "unrelated").duplicate);
    assert!(read(&store, project).unwrap().proven_absent());
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .read_native_project_lifecycle_owner_with_dispatch(&gate, &owner)
        .unwrap()
        .proven_absent());
    drop(gate);
    write(&store, project, 0, "first-lifecycle", "active");
    assert!(!store
        .namespace_current
        .lock()
        .unwrap()
        .lifecycle_absent
        .contains_key(&selected));
    assert!(matches!(
        read(&store, project),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    inspect(&store, project);
    assert!(!read(&store, project).unwrap().proven_absent());
}
fn pair(store: &Store) -> (u64, u64) {
    let gate = store.dispatch_guard().unwrap();
    let mut c = store.lock().unwrap();
    let before = stamp(&c).unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let inventory = CommitInventory {
        primary: app(),
        command: app(),
        events: vec![],
        companions: Default::default(),
    };
    for id in ["lifecycle-pair-1", "lifecycle-pair-2"] {
        PreparedCommit::new(
            id,
            0,
            id,
            &json!({"metadata":id}),
            &[],
            &[],
            &[],
            Some(&inventory),
            0,
        )
        .unwrap()
        .apply(&tx, &KEY, &mut |_| Ok(()))
        .unwrap();
    }
    tx.commit().unwrap();
    store.validate_dispatch_guard(&gate).unwrap();
    before
}
#[test]
fn exact_native_batch_preserves_absence_but_omitted_reordered_or_unrecognized_suffix_cannot() {
    for commands in [
        vec!["lifecycle-pair-1", "lifecycle-pair-2"],
        vec!["lifecycle-pair-2"],
        vec!["lifecycle-pair-2", "lifecycle-pair-1"],
    ] {
        let (_dir, store) = fixture();
        let project = Uuid::new_v4();
        inspect(&store, project);
        let before = pair(&store);
        store.advance_namespace_cache_after_native_batch(&store.lock().unwrap(), before, &commands);
        if commands == ["lifecycle-pair-1", "lifecycle-pair-2"] {
            assert!(read(&store, project).unwrap().proven_absent());
        } else {
            assert!(read(&store, project).is_err());
            assert!(store
                .namespace_current
                .lock()
                .unwrap()
                .lifecycle_absent
                .is_empty());
        }
    }
}
#[test]
fn real_raw_or_other_store_drift_interrupts_original_and_invalidates_complete_absence() {
    for foreign in [false, true] {
        let (dir, store) = fixture();
        let project = Uuid::new_v4();
        inspect(&store, project);
        let other_project = Uuid::new_v4();
        let mut pending = {
            let gate = store.dispatch_guard().unwrap();
            store
                .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, other_project)
                .unwrap()
        };
        assert!(!pending.progress().complete);
        if foreign {
            let other = Store::open(dir.path().join("lifecycle.db"), &KEY).unwrap();
            unrelated(&other, "outside", "outside");
        } else {
            assert_eq!(store.lock().unwrap().execute("UPDATE projections SET value_json=value_json || ' ' WHERE projection_key=?1",[CORE]).unwrap(),1);
        }
        assert!(matches!(
            read(&store, project),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
        assert!(store
            .namespace_current
            .lock()
            .unwrap()
            .lifecycle_absent
            .is_empty());
        let gate = store.dispatch_guard().unwrap();
        let before = counts(&store);
        assert!(matches!(
            store.advance_native_project_lifecycle_inspection_with_dispatch(&gate, &mut pending),
            Err(Error::IntegrityFailed)
        ));
        assert!(pending.progress().interrupted);
        assert!(store
            .advance_native_project_lifecycle_inspection_with_dispatch(&gate, &mut pending)
            .is_err());
        assert_eq!(counts(&store), before);
    }
}
#[test]
fn absence_requires_reverse_closure_and_rejects_malformed_or_wrong_owned_positive() {
    let (_dir, store) = fixture();
    let project = Uuid::new_v4();
    // This is a genuine protected native original, but its public projection
    // has no ownership. Dense coverage alone must not claim absence.
    store
        .commit("unowned-survivor", 0, "unowned-survivor", &json!({}), &[])
        .unwrap();
    refuse_full_inspection(&store, project);
    for mode in 0..4 {
        let (_dir, store) = fixture();
        let project = Uuid::new_v4();
        let mut value = body(project, 1, "active");
        let owner = if mode == 0 { Uuid::new_v4() } else { project };
        if mode == 1 {
            value["generation"] = json!(0);
        }
        if mode == 2 {
            value["state"] = json!("unknown");
        }
        if mode == 3 {
            value["extra"] = json!(true);
        }
        store
            .commit_with_inventory(
                &key(project),
                0,
                "bad-lifecycle",
                &value,
                &[],
                &[],
                &[],
                &CommitInventory::project(&owner.to_string(), 0),
            )
            .unwrap();
        let before = counts(&store);
        let gate = store.dispatch_guard().unwrap();
        assert!(store
            .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, project)
            .is_err());
        assert!(store
            .read_native_project_lifecycle_with_dispatch(&gate, project)
            .is_err());
        assert_eq!(counts(&store), before);
    }
}
#[test]
fn absence_and_positive_entries_share_capacity_and_fixed_initializer_preserves_same_cut() {
    let (_dir, store) = fixture();
    let positive = Uuid::new_v4();
    write(&store, positive, 0, "capacity-positive", "active");
    inspect(&store, positive);
    let first = Uuid::from_u128(100);
    let latest = Uuid::from_u128(100 + MAX_CACHED as u128);
    for i in 0..=MAX_CACHED {
        inspect(&store, Uuid::from_u128(100 + i as u128));
    }
    {
        let cache = store.namespace_current.lock().unwrap();
        assert_eq!(
            cache.entries.len() + cache.lifecycle_absent.len(),
            MAX_CACHED
        );
        assert!(cache.entries.contains_key(&key(positive)));
    }
    assert!(read(&store, first).is_err());
    assert!(read(&store, latest).unwrap().proven_absent());
    let gate = store.dispatch_guard().unwrap();
    let mut census = store
        .begin_native_namespace_census_with_dispatch(
            &gate,
            NativeNamespaceSelection::Admission,
            Uuid::new_v4(),
        )
        .unwrap();
    for _ in 0..2000 {
        if census.progress().unwrap().complete {
            break;
        }
        store
            .advance_native_namespace_census_with_dispatch(&gate, &mut census)
            .unwrap();
    }
    assert!(census.progress().unwrap().complete);
    store
        .initialize_empty_admission_with_dispatch(
            &gate,
            &mut census,
            &[ProjectionGuard {
                key: CORE.into(),
                expected_revision: 1,
            }],
        )
        .unwrap();
    assert!(store
        .read_native_project_lifecycle_with_dispatch(&gate, latest)
        .unwrap()
        .proven_absent());
    let cache = store.namespace_current.lock().unwrap();
    assert_eq!(
        cache.entries.len() + cache.lifecycle_absent.len(),
        MAX_CACHED
    );
    assert!(cache.entries.contains_key("execution.admission.v1"));
}
#[test]
fn genuine_legacy_anchor_cannot_supply_empty_lifecycle_proof() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let c = open_keyed(&path, &KEY, false).unwrap();
    for sql in [
        include_str!("schema.sql"),
        include_str!("schema_v2.sql"),
        include_str!("schema_v3.sql"),
        include_str!("schema_v4.sql"),
        include_str!("schema_v5.sql"),
        include_str!("schema_v6.sql"),
        include_str!("schema_v7.sql"),
        include_str!("schema_v8.sql"),
    ] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 8).unwrap();
    drop(c);
    let store = Store::open(&path, &KEY).unwrap();
    let project = Uuid::new_v4();
    let before = counts(&store);
    let gate = store.dispatch_guard().unwrap();
    assert!(matches!(
        store.prepare_native_project_lifecycle_inspection_with_dispatch(&gate, project),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    assert!(store
        .read_native_project_lifecycle_with_dispatch(&gate, project)
        .is_err());
    assert_eq!(counts(&store), before);
}

#[test]
fn missing_protected_witness_or_truncated_terminal_never_yields_absence() {
    for prefix in [
        "execution-continuity:receipt:v1:",
        "execution-continuity:footprint:v1:",
    ] {
        let (_dir, store) = fixture();
        let project = Uuid::new_v4();
        write(&store, project, 0, "damaged-selected", "deleted");
        let protected = format!("{prefix}{}", hash(b"damaged-selected"));
        remove_public_original(&store, &protected);
        // Surviving original/head/private rows must prevent terminal truncation
        // or a missing exact witness from being interpreted as a shorter cut.
        let before = counts(&store);
        assert!(store
            .load_command_evidence(&key(project), "damaged-selected")
            .unwrap()
            .is_some());
        refuse_full_inspection(&store, project);
        assert_eq!(counts(&store), before);
    }
}

#[test]
fn selected_write_inside_actual_transaction_cannot_reuse_earlier_absence() {
    let (_dir, store) = fixture();
    let project = Uuid::new_v4();
    inspect(&store, project);
    let gate = store.dispatch_guard().unwrap();
    let mut c = store.lock().unwrap();
    let before = stamp(&c).unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(store
        .require_native_project_lifecycle_in(&tx, project, &mut |_| Ok(()))
        .unwrap()
        .proven_absent());
    PreparedCommit::new(
        &key(project),
        0,
        "lifecycle-in-transaction",
        &body(project, 1, "deleting"),
        &[],
        &[],
        &[],
        Some(&CommitInventory::project(&project.to_string(), 0)),
        0,
    )
    .unwrap()
    .apply(&tx, &KEY, &mut |_| Ok(()))
    .unwrap();
    assert!(matches!(
        store.require_native_project_lifecycle_in(&tx, project, &mut |_| Ok(())),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    tx.commit().unwrap();
    store.advance_namespace_cache_after_native_commit(&c, before, "lifecycle-in-transaction");
    drop(c);
    assert!(store
        .read_native_project_lifecycle_with_dispatch(&gate, project)
        .is_err());
    drop(gate);
    inspect(&store, project);
    assert_eq!(
        read(&store, project).unwrap().state(),
        NativeProjectLifecycleState::Deleting
    );
}
