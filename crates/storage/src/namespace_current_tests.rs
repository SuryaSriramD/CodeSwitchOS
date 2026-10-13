use super::*;
use serde_json::json;
const KEY: [u8; 32] = [231; 32];
fn fixture() -> (tempfile::TempDir, Store, Projection) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("current.db"), &KEY).unwrap();
    store
        .commit_with_inventory(
            CORE,
            0,
            "current-fixture-core",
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
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let mut owner = store
        .begin_native_namespace_census_with_dispatch(
            &gate,
            NativeNamespaceSelection::Admission,
            Uuid::new_v4(),
        )
        .unwrap();
    for _ in 0..500 {
        if owner.progress().unwrap().complete {
            break;
        }
        store
            .advance_native_namespace_census_with_dispatch(&gate, &mut owner)
            .unwrap();
    }
    assert!(owner.progress().unwrap().complete);
    let original = store
        .initialize_empty_admission_with_dispatch(
            &gate,
            &mut owner,
            &[ProjectionGuard {
                key: CORE.into(),
                expected_revision: 1,
            }],
        )
        .unwrap();
    drop(gate);
    (directory, store, original.projection)
}
fn write_qualification(store: &Store) -> NativeNamespaceSelection {
    let project = Uuid::new_v4();
    let qualification = Uuid::new_v4();
    let selection = NativeNamespaceSelection::NativeQualification {
        project,
        qualification,
    };
    // Actual inventoried source metadata only; this never supplies a runtime
    // registration or pretends the new selection was already inspected.
    store.commit_with_inventory(&selection.selected().unwrap(), 0, &Uuid::new_v4().to_string(),
        &json!({"id":qualification,"revision":1,"binding":{"projectId":project},"revoked":false}),
        &[], &[], &[], &CommitInventory::project(&project.to_string(), 0)).unwrap();
    selection
}
fn inspect(store: &Store, selection: NativeNamespaceSelection) {
    let gate = store.dispatch_guard().unwrap();
    let mut owner = store
        .prepare_native_namespace_current_with_dispatch(&gate, selection)
        .unwrap()
        .unwrap();
    for _ in 0..500 {
        if owner.progress().complete {
            return;
        }
        store
            .advance_native_namespace_current_with_dispatch(&gate, &mut owner)
            .unwrap();
    }
    panic!("small current fixture did not complete its bounded inspection");
}
fn read(store: &Store, selection: NativeNamespaceSelection, compound: bool) -> Result<Projection> {
    let gate = store.dispatch_guard()?;
    if compound {
        let mut c = store.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let projection =
            store.require_native_namespace_current_in(&tx, selection, &mut |_| Ok(()))?;
        tx.commit()?;
        Ok(projection)
    } else {
        store
            .read_native_namespace_current_with_dispatch(&gate, selection)?
            .ok_or(Error::IntegrityFailed)
    }
}
#[test]
fn uninspected_qualification_never_erases_independent_completed_admission_proof() {
    for compound in [false, true] {
        let (_directory, store, admission) = fixture();
        let qualification = write_qualification(&store);
        assert_eq!(
            read(&store, NativeNamespaceSelection::Admission, compound).unwrap(),
            admission
        );
        let before = store.lock().unwrap().total_changes();
        for _ in 0..3 {
            assert!(matches!(
                read(&store, qualification.clone(), compound),
                Err(Error::RequestClaimArchiveUnavailable)
            ));
            assert_eq!(
                read(&store, NativeNamespaceSelection::Admission, compound).unwrap(),
                admission
            );
        }
        assert_eq!(store.lock().unwrap().total_changes(), before);
        inspect(&store, qualification.clone());
        assert_eq!(read(&store, qualification, compound).unwrap().revision, 1);
        assert_eq!(
            read(&store, NativeNamespaceSelection::Admission, compound).unwrap(),
            admission
        );
        assert_eq!(store.lock().unwrap().total_changes(), before);
    }
}
#[test]
fn mismatched_completed_binding_still_invalidates_all_proofs_at_the_same_stamp() {
    for compound in [false, true] {
        let (_directory, store, _admission) = fixture();
        let qualification = write_qualification(&store);
        inspect(&store, qualification.clone());
        store
            .namespace_current
            .lock()
            .unwrap()
            .entries
            .get_mut("execution.admission.v1")
            .unwrap()
            .digest = "f".repeat(64);
        let before = store.lock().unwrap().total_changes();
        assert!(matches!(
            read(&store, NativeNamespaceSelection::Admission, compound),
            Err(Error::IntegrityFailed)
        ));
        assert!(matches!(
            read(&store, qualification, compound),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
        assert_eq!(store.lock().unwrap().total_changes(), before);
    }
}
#[test]
fn foreign_store_write_invalidates_even_an_uncached_selection_without_returning_data() {
    for compound in [false, true] {
        let (directory, store, _admission) = fixture();
        let qualification = write_qualification(&store);
        let foreign = Store::open(directory.path().join("current.db"), &KEY).unwrap();
        foreign
            .commit_with_inventory(
                "foreign-current-fixture",
                0,
                "foreign-current-write",
                &json!({"v":1}),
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
            .unwrap();
        assert!(matches!(
            read(&store, qualification, compound),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
        assert!(matches!(
            read(&store, NativeNamespaceSelection::Admission, compound),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
    }
}

fn committed_pair(store: &Store) -> (u64, u64) {
    let gate = store.dispatch_guard().unwrap();
    let mut connection = store.lock().unwrap();
    let before = stamp(&connection).unwrap();
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let inventory = CommitInventory {
        primary: app(),
        command: app(),
        events: vec![],
        companions: Default::default(),
    };
    for (key, command) in [
        ("current-pair:first", "current-original:first"),
        ("current-pair:second", "current-original:second"),
    ] {
        let prepared = crate::commit_engine::PreparedCommit::new(
            key,
            0,
            command,
            &json!({"metadata":command}),
            &[],
            &[],
            &[],
            Some(&inventory),
            0,
        )
        .unwrap();
        assert!(
            !prepared
                .apply(&tx, &KEY, &mut |_| Ok(()))
                .unwrap()
                .duplicate
        );
    }
    tx.commit().unwrap();
    store.validate_dispatch_guard(&gate).unwrap();
    before
}
fn notify_pair(store: &Store, before: (u64, u64), commands: &[&str]) {
    let connection = store.lock().unwrap();
    store.advance_namespace_cache_after_native_batch(&connection, before, commands);
}
#[test]
fn complete_ordered_native_batch_preserves_only_previously_completed_current_proofs() {
    for compound in [false, true] {
        let (_directory, store, original) = fixture();
        let before = committed_pair(&store);
        notify_pair(
            &store,
            before,
            &["current-original:first", "current-original:second"],
        );
        assert_eq!(
            read(&store, NativeNamespaceSelection::Admission, compound)
                .unwrap()
                .value,
            original.value
        );
        let c = store.lock().unwrap();
        let cache = store.namespace_current.lock().unwrap();
        assert_eq!(
            cache.entries.len(),
            1,
            "a commit must never seed a new proof"
        );
        assert_eq!(cache.stamp, Some(stamp(&c).unwrap()));
    }
}
#[test]
fn missing_reordered_duplicate_or_extra_native_batch_identity_invalidates_current_proofs() {
    for commands in [
        vec![],
        vec!["current-original:second"],
        vec!["current-original:second", "current-original:first"],
        vec!["current-original:first", "current-original:first"],
        vec!["unknown-original", "current-original:second"],
        vec![
            "current-original:first",
            "current-original:second",
            "extra-original",
        ],
    ] {
        let (_directory, store, _) = fixture();
        let before = committed_pair(&store);
        notify_pair(&store, before, &commands);
        assert!(matches!(
            read(&store, NativeNamespaceSelection::Admission, false),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
        let cache = store.namespace_current.lock().unwrap();
        assert!(cache.entries.is_empty());
        assert!(cache.cut.is_none());
    }
}
#[test]
fn native_batch_cannot_resurrect_invalidated_or_cold_current_proofs() {
    let (directory, store, _) = fixture();
    let before = committed_pair(&store);
    // Reading before a native commit notification invalidates the old stamp.
    assert!(matches!(
        read(&store, NativeNamespaceSelection::Admission, false),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    notify_pair(
        &store,
        before,
        &["current-original:first", "current-original:second"],
    );
    assert!(store.namespace_current.lock().unwrap().entries.is_empty());
    drop(store);
    let cold = Store::open(directory.path().join("current.db"), &KEY).unwrap();
    let cold_stamp = stamp(&cold.lock().unwrap()).unwrap();
    notify_pair(
        &cold,
        cold_stamp,
        &["current-original:first", "current-original:second"],
    );
    assert!(matches!(
        read(&cold, NativeNamespaceSelection::Admission, false),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
#[test]
fn corrupted_batch_original_prevents_advancing_completed_current_proofs() {
    let (_directory, store, _) = fixture();
    let before = committed_pair(&store);
    store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET request_hash='corrupt-original' WHERE command_id=?1",
            ["current-original:first"],
        )
        .unwrap();
    notify_pair(
        &store,
        before,
        &["current-original:first", "current-original:second"],
    );
    assert!(store.namespace_current.lock().unwrap().entries.is_empty());
    assert!(matches!(
        read(&store, NativeNamespaceSelection::Admission, false),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
