//! Real fresh-store/cohort/current-namespace setup for integration fixtures.
//! No provider process, qualification, credential or inference authority.
use codeswitch_orchestrator::{execution::CoreSession, service::CoordinatorService};
use codeswitch_storage::{BlobStore, NativeNamespaceSelection, RetainedApplicationLock, Store};
use std::{os::unix::fs::PermissionsExt, path::Path};
use uuid::Uuid;

pub fn directory() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

pub fn service(
    root: &Path,
    key: &[u8; 32],
    make_service: fn(Store) -> CoordinatorService,
) -> (CoordinatorService, CoreSession, RetainedApplicationLock) {
    let lock = RetainedApplicationLock::acquire(root).unwrap();
    let lease = lock.lease().unwrap();
    let store = Store::open(root.join("projects.db"), key).unwrap();
    let blobs = BlobStore::open(root.join("blobs"), key).unwrap();
    let mut provider = {
        let gate = store.dispatch_guard().unwrap();
        let mut fresh = store.take_fresh_creation(&gate).unwrap();
        let archive = fresh.take_archive_bootstrap(&gate, &blobs).unwrap();
        let provider = fresh
            .take_provider_connections_bootstrap(&gate, &blobs)
            .unwrap();
        let base = store.release_base_with_dispatch(&gate, &lease).unwrap();
        store
            .prepare_release_cohort_enrollment(&gate, base, fresh)
            .unwrap()
            .persist(&gate)
            .unwrap();
        let base = store.release_base_with_dispatch(&gate, &lease).unwrap();
        drop(
            store
                .prepare_fresh_archive_bootstrap(&gate, &base, archive)
                .unwrap(),
        );
        provider
    };
    let service = make_service(store);
    let core = service.begin_execution_lifecycle().unwrap();
    let mut census = service
        .prepare_provider_connection_initialization(&core, provider.original_request_id())
        .unwrap();
    for _ in 0..1000 {
        if census.progress().unwrap().complete {
            break;
        }
        service
            .advance_provider_connection_initialization(&core, &mut census)
            .unwrap();
    }
    assert!(census.progress().unwrap().complete);
    service
        .finish_fresh_provider_connection_initialization(&core, &mut census, &mut provider, &lease)
        .unwrap();
    warm_provider(&service, &core);
    assert!(service
        .inspect_admission_initialization(&core)
        .unwrap()
        .is_none());
    let mut admission = service
        .prepare_admission_initialization(&core, Uuid::new_v4())
        .unwrap();
    let mut complete = false;
    for _ in 0..1000 {
        if service
            .advance_admission_initialization(&core, &mut admission)
            .unwrap()
            .complete
        {
            complete = true;
            break;
        }
    }
    assert!(complete, "original admission census did not complete");
    service
        .finish_admission_initialization(&core, &mut admission)
        .unwrap();
    (service, core, lock)
}

pub fn warm_provider(service: &CoordinatorService, core: &CoreSession) {
    let mut original = service
        .prepare_provider_connection_inspection(core)
        .unwrap()
        .unwrap();
    // One physical row per advance: long-lived fixtures can hold several thousand revisions.
    for _ in 0..20_000 {
        if original.progress().complete {
            return;
        }
        let before = original.progress();
        service
            .advance_provider_connection_inspection(core, &mut original)
            .unwrap_or_else(|error| {
                panic!("original provider census refused after {before:?}: {error:?}")
            });
    }
    let final_progress = original.progress();
    assert!(
        final_progress.complete,
        "original provider current inspection did not complete after 20000 advances: {final_progress:?}"
    );
}

pub fn warm_store(store: &Store) {
    let gate = store.dispatch_guard().unwrap();
    for selection in [
        NativeNamespaceSelection::ProviderConnections,
        NativeNamespaceSelection::Admission,
    ] {
        let mut original = store
            .prepare_native_namespace_current_with_dispatch(&gate, selection)
            .unwrap()
            .unwrap();
        for _ in 0..20_000 {
            if original.progress().complete {
                break;
            }
            let before = original.progress();
            store
                .advance_native_namespace_current_with_dispatch(&gate, &mut original)
                .unwrap_or_else(|error| {
                    panic!("original namespace census refused after {before:?}: {error:?}")
                });
        }
        let final_progress = original.progress();
        assert!(
            final_progress.complete,
            "original current inspection did not complete after 20000 advances: {final_progress:?}"
        );
    }
}
