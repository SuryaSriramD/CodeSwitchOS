//! Actual encrypted Store, complete native source cuts and keyed live backups.
//! These metadata fixtures grant no provider execution or runtime qualification.
use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
const SECRET: [u8; 32] = [212; 32];
struct Fixture {
    root: tempfile::TempDir,
    _output: tempfile::TempDir,
    store: Store,
    _blobs: BlobStore,
    lock: RetainedApplicationLock,
    destination: BackupDestination,
}
fn private_temp() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}
impl Fixture {
    fn new() -> Self {
        let root = private_temp();
        let output = private_temp();
        let lock = RetainedApplicationLock::acquire(root.path()).unwrap();
        let store = Store::open(root.path().join("projects.db"), &SECRET).unwrap();
        let blobs = BlobStore::open(root.path().join("blobs"), &SECRET).unwrap();
        store
            .commit_with_inventory(
                CORE,
                0,
                "provider-fixture-core",
                &json!({"revision":1}),
                &[],
                &[],
                &[],
                &inventory(),
            )
            .unwrap();
        let destination =
            BackupDestination::open_existing_parent(output.path().join("package")).unwrap();
        Self {
            root,
            _output: output,
            store,
            _blobs: blobs,
            lock,
            destination,
        }
    }
    fn backup<'a>(
        &'a self,
        gate: &'a DispatchGuard<'a>,
    ) -> crate::BackupResult<crate::UpgradeBackupSource<'a>> {
        self.store.prepare_upgrade_backup(
            gate,
            UpgradeBackupLocks {
                base: &self.lock,
                selected: None,
            },
            Uuid::new_v4(),
            &self.destination,
            BackupOptions::default(),
            || Ok(()),
        )
    }
    fn census(&self, gate: &DispatchGuard<'_>) -> NativeNamespaceCensus {
        let mut run = self
            .store
            .begin_native_namespace_census_with_dispatch(
                gate,
                NativeNamespaceSelection::ProviderConnections,
                Uuid::new_v4(),
            )
            .unwrap();
        for _ in 0..1000 {
            if run.progress().unwrap().complete {
                return run;
            }
            self.store
                .advance_native_namespace_census_with_dispatch(gate, &mut run)
                .unwrap();
        }
        panic!("native provider absence proof did not complete")
    }
    fn existing(&self, revision: u64, original: &str, value: &Value) {
        self.store
            .commit_with_inventory(
                SELECTED,
                revision - 1,
                original,
                value,
                &[],
                &[],
                &[],
                &inventory(),
            )
            .unwrap();
    }
}
fn warm(store: &Store, gate: &DispatchGuard<'_>) {
    let mut run = store
        .prepare_native_namespace_current_with_dispatch(
            gate,
            NativeNamespaceSelection::ProviderConnections,
        )
        .unwrap()
        .unwrap();
    for _ in 0..1000 {
        if run.progress().complete {
            return;
        }
        let before = run.progress();
        store
            .advance_native_namespace_current_with_dispatch(gate, &mut run)
            .unwrap_or_else(|error| {
                panic!("native provider census refused after {before:?}: {error:?}")
            });
    }
    panic!("native provider current proof did not complete")
}
fn guards() -> Vec<ProjectionGuard> {
    vec![ProjectionGuard {
        key: CORE.into(),
        expected_revision: 1,
    }]
}
fn value(revision: u64) -> Value {
    json!({"registry":{"revision":revision,"connections":[]},"digest":hash(&revision.to_be_bytes())})
}
fn counts(store: &Store) -> (u64, u64, u64) {
    store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
}
#[test]
fn live_backup_empty_initializer_activates_atomically_and_cold_history_does_not_warm_current() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let mut run = f.census(&gate);
    let original = run.original;
    let mut source = f.backup(&gate).unwrap();
    let verified = source.create_verified().unwrap();
    assert_eq!(verified.conversation_admission_format(), Some(1));
    let receipt = f
        .store
        .initialize_empty_provider_connections_with_backup_with_dispatch(
            &gate,
            &mut run,
            &verified,
            &guards(),
        )
        .unwrap();
    assert_eq!(
        receipt.projection.value["registry"],
        json!({"revision":1,"connections":[]})
    );
    assert_eq!(marker(&f.store.lock().unwrap()).unwrap(), 3);
    assert!(f
        .store
        .provider_connections_current_activated_with_dispatch(&gate)
        .unwrap());
    assert!(verified.revalidate_with_dispatch(&f.store, &gate).is_err());
    let after = counts(&f.store);
    assert!(f
        .store
        .initialize_empty_provider_connections_with_backup_with_dispatch(
            &gate,
            &mut run,
            &verified,
            &guards()
        )
        .is_err());
    assert_eq!(counts(&f.store), after);
    drop(source);
    drop(gate);
    let reopened = Store::open(f.root.path().join("projects.db"), &SECRET).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    let historical = reopened
        .read_native_namespace_initialization_with_dispatch(
            &gate,
            NativeNamespaceSelection::ProviderConnections,
            original,
        )
        .unwrap()
        .unwrap();
    assert_eq!(historical.projection, receipt.projection);
    assert_eq!(historical.result, receipt.result);
    assert!(reopened
        .read_native_namespace_current_with_dispatch(
            &gate,
            NativeNamespaceSelection::ProviderConnections
        )
        .is_err());
    warm(&reopened, &gate);
    assert_eq!(
        reopened
            .read_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::ProviderConnections
            )
            .unwrap(),
        Some(receipt.projection)
    );
    assert_eq!(counts(&reopened), after);
}
#[test]
fn owned_existing_registry_requires_complete_current_proof_and_keeps_history_original() {
    let f = Fixture::new();
    let old = value(1);
    f.existing(1, "provider-original-one", &old);
    let gate = f.store.dispatch_guard().unwrap();
    let mut source = f.backup(&gate).unwrap();
    let verified = source.create_verified().unwrap();
    let before = counts(&f.store);
    assert!(f
        .store
        .activate_provider_connections_with_backup_with_dispatch(&gate, &verified, &guards())
        .is_err());
    assert_eq!(counts(&f.store), before);
    warm(&f.store, &gate);
    let activation = f
        .store
        .activate_provider_connections_with_backup_with_dispatch(&gate, &verified, &guards())
        .unwrap();
    assert_eq!(
        activation.value["registryOriginal"],
        json!("provider-original-one")
    );
    assert_eq!(
        f.store
            .read_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::ProviderConnections
            )
            .unwrap()
            .unwrap()
            .value,
        old
    );
    drop(source);
    drop(gate);
    let gate = f.store.dispatch_guard().unwrap();
    // Once activated, even this metadata fixture must use the fixed current
    // provider transaction; generic commits cannot bypass its write permit.
    let second = NewEvent::new(
        "application:connections",
        "providerConnectionBound",
        json!({"fixture":"second owned registry"}),
    );
    let committed = f
        .store
        .commit_provider_connections_with_dispatch(
            &gate,
            1,
            "provider-original-two",
            &value(2),
            &second,
        )
        .unwrap();
    assert!(!committed.duplicate);
    assert_eq!(
        f.store
            .authenticated_command_projection(SELECTED, "provider-original-one")
            .unwrap()
            .unwrap()
            .projection,
        old
    );
    assert!(f
        .store
        .provider_connections_current_activated_with_dispatch(&gate)
        .unwrap());
    assert_eq!(
        f.store
            .read_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::ProviderConnections
            )
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    let before = counts(&f.store);
    drop(gate);
    let reopened = Store::open(f.root.path().join("projects.db"), &SECRET).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert!(reopened.read_provider_connections_current().is_err());
    warm(&reopened, &gate);
    let current = reopened.read_provider_connections_current().unwrap();
    assert_eq!(current.revision, 2);
    assert_eq!(current.value, value(2));
    assert_eq!(counts(&reopened), before);
    assert_eq!(
        reopened
            .authenticated_command_projection(SELECTED, "provider-original-one")
            .unwrap()
            .unwrap()
            .projection,
        old
    );
}
#[test]
fn backup_cannot_be_substituted_by_foreign_store_or_used_after_an_actual_source_write() {
    for foreign in [false, true] {
        let f = Fixture::new();
        let other = Fixture::new();
        let gate = f.store.dispatch_guard().unwrap();
        let other_gate = other.store.dispatch_guard().unwrap();
        let mut run = f.census(&gate);
        let mut source = if foreign {
            other.backup(&other_gate)
        } else {
            f.backup(&gate)
        }
        .unwrap();
        let verified = source.create_verified().unwrap();
        if !foreign {
            f.store
                .commit_with_inventory_with_dispatch(
                    &gate,
                    "provider-fixture-other",
                    0,
                    "provider-fixture-other-original",
                    &json!({"revision":1}),
                    &[],
                    &[],
                    &[],
                    &inventory(),
                )
                .unwrap();
        }
        let before = counts(&f.store);
        assert!(f
            .store
            .initialize_empty_provider_connections_with_backup_with_dispatch(
                &gate,
                &mut run,
                &verified,
                &guards()
            )
            .is_err());
        assert_eq!(marker(&f.store.lock().unwrap()).unwrap(), 1);
        assert_eq!(counts(&f.store), before);
    }
}
#[test]
fn original_backup_and_census_do_not_adopt_missing_selected_history_or_stale_public_head() {
    let f = Fixture::new();
    let old = value(1);
    f.existing(1, "provider-first", &old);
    let saved: (String,String,String) = f.store.lock().unwrap().query_row("SELECT origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[SELECTED],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    f.existing(2, "provider-disconnect", &value(2));
    let c = f.store.lock().unwrap();
    c.execute(
        "UPDATE projections SET revision=1,value_json=?2 WHERE projection_key=?1",
        rusqlite::params![SELECTED, serde_json::to_string(&old).unwrap()],
    )
    .unwrap();
    c.execute("UPDATE data_inventory_records SET origin_command_id=?2,content_hash=?3,ownership_json=?4 WHERE record_kind='projection' AND record_id=?1",rusqlite::params![SELECTED,saved.0,saved.1,saved.2]).unwrap();
    drop(c);
    let gate = f.store.dispatch_guard().unwrap();
    let before = counts(&f.store);
    let prepared = f.store.prepare_native_namespace_current_with_dispatch(
        &gate,
        NativeNamespaceSelection::ProviderConnections,
    );
    match prepared {
        Err(_) => {}
        Ok(Some(mut run)) => {
            let mut refused = false;
            for _ in 0..1000 {
                assert!(
                    !run.progress().complete,
                    "rolled-back provider head must never become current"
                );
                if f.store
                    .advance_native_namespace_current_with_dispatch(&gate, &mut run)
                    .is_err()
                {
                    refused = true;
                    break;
                }
            }
            assert!(refused && run.progress().interrupted && !run.progress().complete);
        }
        Ok(None) => panic!("retained old public head must not become absence"),
    }
    assert!(f
        .store
        .read_native_namespace_current_with_dispatch(
            &gate,
            NativeNamespaceSelection::ProviderConnections
        )
        .is_err());
    assert_eq!(counts(&f.store), before);
}
#[test]
fn downgrade_missing_fixed_head_and_missing_original_witness_refuse_store_open() {
    for damage in 0..4 {
        let f = Fixture::new();
        let gate = f.store.dispatch_guard().unwrap();
        let mut run = f.census(&gate);
        let mut source = f.backup(&gate).unwrap();
        let verified = source.create_verified().unwrap();
        f.store
            .initialize_empty_provider_connections_with_backup_with_dispatch(
                &gate,
                &mut run,
                &verified,
                &guards(),
            )
            .unwrap();
        drop(source);
        let c = f.store.lock().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        match damage {
            0 => {
                c.execute(
                    "UPDATE storage_format_versions SET version=1 WHERE format=?1",
                    [FORMAT],
                )
                .unwrap();
            }
            1 => {
                c.execute("DELETE FROM projections WHERE projection_key=?1", [KEY])
                    .unwrap();
            }
            2 => {
                assert_eq!(
                    c.execute(
                        "DELETE FROM projections WHERE projection_key=?1",
                        [format!(
                            "execution.continuity.footprint.v1.{}",
                            hash(COMMAND.as_bytes())
                        )],
                    )
                    .unwrap(),
                    1
                );
            }
            _ => {
                c.execute(
                    "DELETE FROM storage_format_versions WHERE format=?1",
                    [FORMAT],
                )
                .unwrap();
            }
        }
        drop(c);
        drop(gate);
        assert!(Store::open(f.root.path().join("projects.db"), &SECRET).is_err());
    }
}
#[test]
fn generic_fixed_activation_and_provider_initializer_cannot_mint_reserved_authority() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let mut run = f.census(&gate);
    let before = counts(&f.store);
    assert!(f
        .store
        .initialize_native_namespace(&gate, &mut run, &value(1), &guards(), &mut |_| Ok(()))
        .is_err());
    assert!(f
        .store
        .commit_with_inventory_with_dispatch(
            &gate,
            KEY,
            0,
            COMMAND,
            &json!({"format":1}),
            &[],
            &[],
            &[],
            &inventory()
        )
        .is_err());
    assert_eq!(counts(&f.store), before);
    assert_eq!(marker(&f.store.lock().unwrap()).unwrap(), 1);
}
#[test]
fn fixed_initializer_faults_never_split_registry_activation_and_marker_and_lost_ack_is_historical()
{
    for failure in 0..5 {
        let f = Fixture::new();
        let gate = f.store.dispatch_guard().unwrap();
        let mut run = f.census(&gate);
        let original = run.original;
        let mut source = f.backup(&gate).unwrap();
        let verified = source.create_verified().unwrap();
        let authority = Authority::backup(
            &f.store,
            &gate,
            &verified,
            run.scan.digest().into(),
            run.stamp,
        )
        .unwrap();
        let value = empty(original, run.scan.digest()).unwrap();
        let before = counts(&f.store);
        let mut staged = 0;
        let result = f.store.initialize_native_namespace_with_provider(
            &gate,
            &mut run,
            &value,
            &guards(),
            Some(authority),
            &mut |boundary| {
                if boundary == observation::CommitBoundary::ProjectionStaged {
                    staged += 1;
                }
                if (failure < 3
                    && boundary == observation::CommitBoundary::ProjectionStaged
                    && staged == failure + 1)
                    || (failure == 3 && boundary == observation::CommitBoundary::BeforeCommit)
                    || (failure == 4 && boundary == observation::CommitBoundary::Committed)
                {
                    return Err(Error::InvalidInput);
                }
                Ok(())
            },
        );
        assert!(result.is_err());
        assert!(run.consumed);
        if failure < 4 {
            assert_eq!(counts(&f.store), before);
            assert_eq!(marker(&f.store.lock().unwrap()).unwrap(), 1);
            assert!(!f
                .store
                .provider_connections_current_activated_with_dispatch(&gate)
                .unwrap());
            assert!(f.store.load_projection(SELECTED).unwrap().is_none());
        } else {
            assert_eq!(marker(&f.store.lock().unwrap()).unwrap(), 3);
            let original = f
                .store
                .read_native_namespace_initialization_with_dispatch(
                    &gate,
                    NativeNamespaceSelection::ProviderConnections,
                    original,
                )
                .unwrap()
                .unwrap();
            assert_eq!(original.projection.value, value);
            assert!(f
                .store
                .provider_connections_current_activated_with_dispatch(&gate)
                .unwrap());
            assert!(f
                .store
                .read_native_namespace_current_with_dispatch(
                    &gate,
                    NativeNamespaceSelection::ProviderConnections
                )
                .is_err());
        }
    }
}

fn activate_empty(f: &Fixture) {
    let gate = f.store.dispatch_guard().unwrap();
    let mut run = f.census(&gate);
    let mut source = f.backup(&gate).unwrap();
    let verified = source.create_verified().unwrap();
    f.store
        .initialize_empty_provider_connections_with_backup_with_dispatch(
            &gate,
            &mut run,
            &verified,
            &guards(),
        )
        .unwrap();
    drop(source);
    warm(&f.store, &gate);
}
#[test]
fn current_provider_read_refuses_outside_write_after_its_snapshot() {
    let f = Fixture::new();
    activate_empty(&f);
    let other = Connection::open(f.root.path().join("projects.db")).unwrap();
    other
        .pragma_update(None, "key", format!("x'{}'", "d4".repeat(32)))
        .unwrap();
    let before = counts(&f.store);
    let read = f.store.read_provider_connections_current_observed(|| {
        assert_eq!(
            other.execute(
                "UPDATE projections SET value_json=value_json || ' ' WHERE projection_key=?1",
                [SELECTED]
            )?,
            1
        );
        Ok(())
    });
    assert!(matches!(read, Err(Error::IntegrityFailed)));
    assert!(f.store.read_provider_connections_current().is_err());
    assert_eq!(counts(&f.store), before);
}
#[test]
fn activated_provider_writes_require_fixed_current_transaction_and_keep_original_retry() {
    let f = Fixture::new();
    activate_empty(&f);
    let event = NewEvent::new(
        "application:connections",
        "providerConnectionBound",
        json!({"fixture":"metadata"}),
    );
    let next = value(2);
    let before = counts(&f.store);
    assert!(f
        .store
        .commit_with_inventory(
            SELECTED,
            1,
            "generic-provider-write",
            &next,
            std::slice::from_ref(&event),
            &[],
            &[],
            &CommitInventory {
                events: vec![inventory().primary.clone()],
                ..inventory()
            }
        )
        .is_err());
    assert_eq!(counts(&f.store), before);
    let gate = f.store.dispatch_guard().unwrap();
    let result = f
        .store
        .commit_provider_connections_with_dispatch(&gate, 1, "fixed-provider-write", &next, &event)
        .unwrap();
    assert!(!result.duplicate);
    assert_eq!(
        f.store
            .read_provider_connections_current_with_dispatch(&gate)
            .unwrap()
            .value,
        next
    );
    let after = counts(&f.store);
    // Genuine unrelated native metadata still advances the same complete proof.
    f.store
        .commit_with_inventory_with_dispatch(
            &gate,
            "provider-test-other",
            0,
            "provider-test-other",
            &json!({"revision":1}),
            &[],
            &[],
            &[],
            &inventory(),
        )
        .unwrap();
    assert_eq!(
        f.store
            .read_provider_connections_current_with_dispatch(&gate)
            .unwrap()
            .revision,
        2
    );
    // Raw drift invalidates current admission. It cannot erase the exact old
    // completed operation or authorize another fresh provider mutation.
    f.store.lock().unwrap().execute("UPDATE projections SET value_json=value_json || ' ' WHERE projection_key='provider-test-other'",[]).unwrap();
    assert!(f
        .store
        .read_provider_connections_current_with_dispatch(&gate)
        .is_err());
    let before_retry = counts(&f.store);
    let duplicate = f
        .store
        .commit_provider_connections_with_dispatch(&gate, 1, "fixed-provider-write", &next, &event)
        .unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(duplicate.revision, result.revision);
    assert_eq!(counts(&f.store), before_retry);
    assert!(f
        .store
        .commit_provider_connections_with_dispatch(&gate, 2, "new-after-drift", &value(3), &event)
        .is_err());
    assert_eq!(counts(&f.store), before_retry);
    assert!(before_retry.0 > after.0);
}
