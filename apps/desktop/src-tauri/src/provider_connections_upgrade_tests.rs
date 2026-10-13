//! Real first startup thread, retained locks, encrypted Store and verified live
//! backup. No provider authentication, runtime profile or inference is created.
use super::*;
use crate::{
    application_lock::ApplicationOwnership,
    native_activity::{Family, NativeActivity},
    startup::Startup,
    startup_resources::UnpublishedStartupResources,
};
use codeswitch_storage::{BlobStore, RetainedApplicationLock, Store};
use std::{
    os::unix::fs::PermissionsExt,
    sync::{mpsc, Arc},
};
const SECRET: [u8; 32] = [221; 32];
fn private() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}
#[test]
fn actual_unpublished_cold_metadata_gets_one_backup_and_no_restored_readiness() {
    for mode in 0..4 {
        let foreign_task = mode == 3;
        let stopped = mode == 2;
        let root = private();
        let backups = private();
        let lock = RetainedApplicationLock::acquire(root.path()).unwrap();
        let lease = lock.lease().unwrap();
        let store = Store::open(root.path().join("projects.db"), &SECRET).unwrap();
        let blobs = BlobStore::open(root.path().join("blobs"), &SECRET).unwrap();
        let setup = StartupControl::new();
        let held = crate::application_lock::ApplicationLockLease::Retained {
            base: lease,
            selected: None,
        };
        let creation = setup
            .retain_release_cohort_and_prepare_provider(&store, &held, &blobs)
            .unwrap();
        let service =
            CoordinatorService::new_for_application(store, root.path().join("workspaces")).unwrap();
        service.begin_execution_lifecycle().unwrap();
        drop(creation);
        drop(service);
        drop(blobs);
        drop(held);
        let database = root.path().join("projects.db");
        let blob_path = root.path().join("blobs");
        let workspace = root.path().join("workspaces");
        let parent = backups.path().join("metadata-upgrades");
        let owner = NativeActivity::new();
        let prior = if foreign_task {
            Some(owner.admit(Family::Startup, Uuid::new_v4()).unwrap())
        } else {
            None
        };
        let startup = Arc::new(Startup::<()>::new());
        let (send, receive) = mpsc::sync_channel(1);
        let database_worker = database.clone();
        startup
            .start_tracked(&owner, move |control| {
                let store = Store::open(&database_worker, &SECRET).map_err(|e| e.to_string())?;
                let blobs = BlobStore::open(blob_path, &SECRET).map_err(|e| e.to_string())?;
                let service = CoordinatorService::new_for_application(store, workspace)
                    .map_err(|e| e.to_string())?;
                let session = service
                    .begin_execution_lifecycle()
                    .map_err(|e| e.to_string())?;
                let ownership = ApplicationOwnership {
                    base: lock,
                    selected: None,
                };
                let lease = ownership.lease().map_err(|e| e.to_string())?;
                let mut unpublished =
                    UnpublishedStartupResources::new(service, blobs, session, ownership);
                let observation = unpublished.with_unpublished(|resources| {
                    control.initialize_provider_connections(
                        resources.service(),
                        resources.session(),
                        &lease,
                        None,
                    );
                    assert_eq!(
                        control.provider_connections.lock().unwrap().phase,
                        Phase::Unavailable
                    );
                    STOP_AFTER_BACKUP.set(stopped);
                    LOSE_UPGRADE_REPLY.set(mode == 1);
                    control.initialize_existing_provider_metadata(&resources, &parent);
                    let state = control.provider_connections.lock().unwrap().clone();
                    if foreign_task || stopped {
                        assert_eq!(state.phase, Phase::Unavailable);
                        assert!(resources.service().connections().is_err());
                        if foreign_task {
                            assert!(!parent.exists());
                        } else {
                            assert!(control.stop_token().is_cancelled());
                            assert!(parent
                                .join(format!("provider-current-{}", state.original.unwrap()))
                                .is_dir());
                            assert!(resources
                                .service()
                                .read_original_provider_metadata_upgrade(
                                    resources.session(),
                                    state.original.unwrap()
                                )
                                .unwrap()
                                .is_none());
                        }
                    } else {
                        assert_eq!(state.phase, Phase::Ready);
                        let current = resources.service().connections().unwrap();
                        assert_eq!(current.revision, 1);
                        assert!(current.connections.is_empty());
                        assert_eq!(
                            resources
                                .service()
                                .read_original_provider_metadata_upgrade(
                                    resources.session(),
                                    state.original.unwrap()
                                )
                                .unwrap(),
                            Some(current)
                        );
                        let package =
                            parent.join(format!("provider-current-{}", state.original.unwrap()));
                        assert!(package.is_dir());
                        // Repeat is status-only: no second UUID, package or write.
                        control.initialize_existing_provider_metadata(&resources, &parent);
                        assert_eq!(
                            control.provider_connections.lock().unwrap().original,
                            state.original
                        );
                    }
                    state
                });
                // Publishing after the synchronous backup proves its exact capture
                // was explicitly released, not silently abandoned or reconstructed.
                let published = unpublished.publish();
                control.retain_published(
                    &published.service,
                    &published.session,
                    &published.blobs,
                    &lease,
                )?;
                send.send(observation).map_err(|e| e.to_string())?;
                Ok(())
            })
            .unwrap();
        let observed = receive.recv_timeout(Duration::from_secs(120)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if !matches!(
                startup.status().unwrap().phase,
                crate::startup::StartupPhase::Starting
            ) {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(
            observed.phase,
            if foreign_task || stopped {
                Phase::Unavailable
            } else {
                Phase::Ready
            }
        );
        let cold = Store::open(&database, &SECRET).unwrap();
        assert!(cold.read_provider_connections_current().is_err());
        let gate = cold.dispatch_guard().unwrap();
        assert_eq!(
            cold.provider_connections_current_activated_with_dispatch(&gate)
                .unwrap(),
            !foreign_task && !stopped
        );
        drop(prior);
    }
}
#[test]
fn absent_real_startup_owner_never_creates_a_backup() {
    let root = private();
    let output = private();
    let lock = RetainedApplicationLock::acquire(root.path()).unwrap();
    let store = Store::open(root.path().join("projects.db"), &SECRET).unwrap();
    let blobs = BlobStore::open(root.path().join("blobs"), &SECRET).unwrap();
    let service =
        CoordinatorService::new_for_application(store, root.path().join("workspaces")).unwrap();
    let session = service.begin_execution_lifecycle().unwrap();
    let mut resources = UnpublishedStartupResources::new(
        service,
        blobs,
        session,
        ApplicationOwnership {
            base: lock,
            selected: None,
        },
    );
    let control = StartupControl::new();
    control.provider_connections.lock().unwrap().phase = Phase::Unavailable;
    let parent = output.path().join("not-created");
    resources.with_unpublished(|resources| {
        control.initialize_existing_provider_metadata(&resources, &parent)
    });
    assert!(!parent.exists());
    assert_eq!(
        control.provider_connections.lock().unwrap().phase,
        Phase::Unavailable
    );
}
