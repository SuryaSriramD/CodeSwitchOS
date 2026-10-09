use super::*;
use crate::native_activity::resources::tests::Fixture;
use codeswitch_storage::ordinary_archive::{ArchiveIdentityRunPhase, SourceNamespace};
use serde_json::json;
fn backend(f: &Fixture) -> Backend {
    Backend {
        service: Arc::clone(&f.service),
        session: Arc::clone(&f.session),
        blobs: Arc::clone(&f.blobs),
        workspace_root: f.runtime().lock().unwrap().workspace_root.clone(),
        _application_lock: f.lease.try_clone().unwrap(),
    }
}
fn database(f: &Fixture) -> Store {
    Store::open(
        f.runtime()
            .lock()
            .unwrap()
            .application_directory
            .join("state.db"),
        &[71; 32],
    )
    .unwrap()
}
fn freeze(store: &Store) {
    store.commit(SourceNamespace::Journal.key(),0,"actual-desktop-original",&json!({"conversations":[{"id":Uuid::new_v4(),"projectId":Uuid::new_v4(),"turns":[{"id":Uuid::new_v4(),"commandId":Uuid::new_v4()}]}]}),&[]).unwrap();
    let gate = store.dispatch_guard().unwrap();
    store
        .begin_archive_migration(&gate, &"a".repeat(64), 0)
        .unwrap();
}
#[test]
fn actual_desktop_driver_requires_frozen_source_and_completes_only_identity_coverage() {
    let f = Fixture::new();
    let backend = backend(&f);
    let ledger = NativeActivity::new();
    assert!(IdentityMigrationDriver::open(&backend, &ledger).is_err());
    let store = database(&f);
    freeze(&store);
    let mut driver = IdentityMigrationDriver::open(&backend, &ledger).unwrap();
    let result = driver.step().unwrap();
    assert_eq!(
        result.phase,
        ArchiveIdentityRunPhase::CompleteIdentityCoverage
    );
    assert_eq!(result.progress.visited_identities, 1);
    assert!(matches!(
        backend
            .service
            .ordinary_history_mode(&backend.session)
            .unwrap(),
        OrdinaryHistoryMode::Frozen { .. }
    ));
    drop(driver);
    assert!(IdentityMigrationDriver::open(&backend, &ledger).is_err());
}
#[test]
fn actual_desktop_driver_refuses_foreign_write_and_current_core_drift_without_restart() {
    for core in [false, true] {
        let f = Fixture::new();
        let backend = backend(&f);
        let store = database(&f);
        freeze(&store);
        let ledger = NativeActivity::new();
        let mut driver = IdentityMigrationDriver::open(&backend, &ledger).unwrap();
        if core {
            let _replacement = f.service.begin_execution_lifecycle().unwrap();
        } else {
            store
                .commit("other.owner", 0, "external", &json!({"value":1}), &[])
                .unwrap();
        }
        assert!(driver.step().is_err());
        assert!(driver.step().is_err());
        let gate = store.dispatch_guard().unwrap();
        assert_eq!(
            store
                .archive_identity_migration_progress(&gate)
                .unwrap()
                .visited_identities,
            0
        );
    }
}
