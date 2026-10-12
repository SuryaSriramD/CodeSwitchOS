//! Fixed metadata fixtures exercise genuine encrypted creation/cohort custody.
//! Core-shaped originals are synthetic; actual Coordinator startup is qualified
//! separately. No fixture creates a provider profile or grants inference.
use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
const SECRET: [u8; 32] = [213; 32];
struct Fixture {
    root: tempfile::TempDir,
    _lock: RetainedApplicationLock,
    lease: RetainedApplicationLockLease,
    store: Store,
    blobs: BlobStore,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let lock = RetainedApplicationLock::acquire(root.path()).unwrap();
        let lease = lock.lease().unwrap();
        let store = Store::open(root.path().join("projects.db"), &SECRET).unwrap();
        let blobs = BlobStore::open(root.path().join("blobs"), &SECRET).unwrap();
        Self {
            root,
            _lock: lock,
            lease,
            store,
            blobs,
        }
    }
    fn derive(&self) -> FreshProviderConnectionsBootstrap {
        let gate = self.store.dispatch_guard().unwrap();
        let mut creation = self.store.take_fresh_creation(&gate).unwrap();
        let archive = creation.take_archive_bootstrap(&gate, &self.blobs).unwrap();
        let owner = creation
            .take_provider_connections_bootstrap(&gate, &self.blobs)
            .unwrap();
        assert!(creation
            .take_provider_connections_bootstrap(&gate, &self.blobs)
            .is_err());
        let base = self
            .store
            .release_base_with_dispatch(&gate, &self.lease)
            .unwrap();
        self.store
            .prepare_release_cohort_enrollment(&gate, base, creation)
            .unwrap()
            .persist(&gate)
            .unwrap();
        // The separate archive derivative remains valid before beginCore; this
        // does not persist its freeze or alter either native metadata identity.
        let base = self
            .store
            .release_base_with_dispatch(&gate, &self.lease)
            .unwrap();
        let _archive = self
            .store
            .prepare_fresh_archive_bootstrap(&gate, &base, archive)
            .unwrap();
        owner
    }
    fn core(&self) -> (Uuid, u64) {
        let instance = Uuid::new_v4();
        let command = "provider-startup-core";
        let value = json!({"snapshot":{"revision":1,"coreInstance":instance,"coreGeneration":1},"digest":hash(&serde_json::to_vec(&("beginCore",command,0u64)).unwrap())});
        let mut attribution = inventory();
        attribution.events.push(app());
        self.store
            .commit_with_inventory(
                CORE,
                0,
                command,
                &value,
                &[NewEvent::new(
                    "application:execution",
                    "executionAuthorityChanged",
                    json!({"type":"coreStarted","coreGeneration":1,"coreInstance":instance}),
                )],
                &[],
                &[],
                &attribution,
            )
            .unwrap();
        (instance, 1)
    }
    fn census(&self, gate: &DispatchGuard<'_>, original: Uuid) -> Result<NativeNamespaceCensus> {
        let mut run = self.store.begin_native_namespace_census_with_dispatch(
            gate,
            NativeNamespaceSelection::ProviderConnections,
            original,
        )?;
        for _ in 0..1000 {
            if run.progress()?.complete {
                return Ok(run);
            }
            self.store
                .advance_native_namespace_census_with_dispatch(gate, &mut run)?;
        }
        Err(Error::InvalidInput)
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
}
fn guards() -> Vec<ProjectionGuard> {
    vec![ProjectionGuard {
        key: CORE.into(),
        expected_revision: 1,
    }]
}
#[test]
fn only_actual_creation_exact_cohort_core_and_empty_physical_store_skip_recovery_backup() {
    let f = Fixture::new();
    let mut owner = f.derive();
    let original = owner.original_request_id();
    let core = f.core();
    let gate = f.store.dispatch_guard().unwrap();
    let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
    let mut run = f.census(&gate, original).unwrap();
    let receipt = f
        .store
        .initialize_empty_provider_connections_from_creation_with_dispatch(
            &gate,
            &base,
            &mut owner,
            &mut run,
            core,
            &guards(),
        )
        .unwrap();
    assert_eq!(receipt.original, original);
    assert_eq!(
        receipt.projection.value["registry"],
        json!({"revision":1,"connections":[]})
    );
    assert_eq!(marker(&f.store.lock().unwrap()).unwrap(), 3);
    assert!(f
        .store
        .read_archive_migration_freeze(&gate)
        .unwrap()
        .is_none());
    let c = f.store.lock().unwrap();
    assert_eq!(
        c.query_row(
            "SELECT version FROM storage_format_versions WHERE format='direct_chat_journal'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    assert_eq!(
        c.query_row("SELECT count(*) FROM request_claim_roots", [], |r| r
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
    drop(c);
    let after = f.counts();
    assert!(f
        .store
        .initialize_empty_provider_connections_from_creation_with_dispatch(
            &gate,
            &base,
            &mut owner,
            &mut run,
            core,
            &guards()
        )
        .is_err());
    assert_eq!(f.counts(), after);
    drop(gate);
    let reopened = Store::open(f.root.path().join("projects.db"), &SECRET).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert!(reopened.take_fresh_creation(&gate).is_err());
    let saved = reopened
        .read_native_namespace_initialization_with_dispatch(
            &gate,
            NativeNamespaceSelection::ProviderConnections,
            original,
        )
        .unwrap()
        .unwrap();
    assert_eq!(saved.projection, receipt.projection);
    assert_eq!(saved.result, receipt.result);
    assert!(reopened
        .read_native_namespace_current_with_dispatch(
            &gate,
            NativeNamespaceSelection::ProviderConnections
        )
        .is_err());
}
#[test]
fn unrelated_original_blob_drift_wrong_core_and_replaced_directory_spend_fresh_attempt_without_writes(
) {
    for damage in 0..5 {
        let f = Fixture::new();
        let mut owner = f.derive();
        let mut core = f.core();
        match damage {
            0 => {
                f.store
                    .commit_with_inventory(
                        "unrelated",
                        0,
                        "unrelated-original",
                        &json!({"v":1}),
                        &[],
                        &[],
                        &[],
                        &inventory(),
                    )
                    .unwrap();
            }
            1 => {
                f.blobs
                    .put(b"owned-or-unowned-content-still-needs-backup")
                    .unwrap();
            }
            2 => {
                core.0 = Uuid::new_v4();
            }
            3 => {
                std::fs::rename(f.root.path().join("blobs"), f.root.path().join("old-blobs"))
                    .unwrap();
                let _replacement = BlobStore::open(f.root.path().join("blobs"), &SECRET).unwrap();
            }
            _ => {
                f.store
                    .lock()
                    .unwrap()
                    .execute(
                        "INSERT INTO request_claim_nodes(hash,node_json) VALUES(?1,'{}')",
                        [hash(b"orphan-request-node")],
                    )
                    .unwrap();
            }
        }
        let gate = f.store.dispatch_guard().unwrap();
        let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
        let mut run = f.census(&gate, owner.original).unwrap();
        let before = f.counts();
        assert!(f
            .store
            .initialize_empty_provider_connections_from_creation_with_dispatch(
                &gate,
                &base,
                &mut owner,
                &mut run,
                core,
                &guards()
            )
            .is_err());
        assert!(owner.attempted);
        assert_eq!(f.counts(), before);
        assert_eq!(marker(&f.store.lock().unwrap()).unwrap(), 1);
        assert!(f.store.load_projection(SELECTED).unwrap().is_none());
    }
}
#[test]
fn existing_empty_reopen_and_nonempty_creation_cannot_derive_new_backup_exemption() {
    let f = Fixture::new();
    let reopened = Store::open(f.root.path().join("projects.db"), &SECRET).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert!(reopened.take_fresh_creation(&gate).is_err());
    drop(gate);
    f.blobs.put(b"existing-content").unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let mut creation = f.store.take_fresh_creation(&gate).unwrap();
    assert!(creation
        .take_provider_connections_bootstrap(&gate, &f.blobs)
        .is_err());
    assert!(creation
        .take_provider_connections_bootstrap(&gate, &f.blobs)
        .is_err());
}
#[test]
fn lost_reply_cold_recovery_reads_only_original_and_partial_publication_is_atomic() {
    for lost in [false, true] {
        let f = Fixture::new();
        let mut owner = f.derive();
        let original = owner.original;
        let core = f.core();
        let gate = f.store.dispatch_guard().unwrap();
        let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
        let mut run = f.census(&gate, original).unwrap();
        let before = f.counts();
        assert!(f
            .store
            .initialize_empty_provider_connections_from_creation_observed(
                &gate,
                &base,
                &mut owner,
                &mut run,
                core,
                &guards(),
                &mut |boundary| {
                    if boundary
                        == if lost {
                            observation::CommitBoundary::Committed
                        } else {
                            observation::CommitBoundary::BeforeCommit
                        }
                    {
                        return Err(Error::InvalidInput);
                    }
                    Ok(())
                }
            )
            .is_err());
        assert!(owner.attempted && run.consumed);
        if !lost {
            assert_eq!(f.counts(), before);
        }
        drop(gate);
        let reopened = Store::open(f.root.path().join("projects.db"), &SECRET).unwrap();
        let gate = reopened.dispatch_guard().unwrap();
        assert!(reopened.take_fresh_creation(&gate).is_err());
        let saved = reopened
            .read_native_namespace_initialization_with_dispatch(
                &gate,
                NativeNamespaceSelection::ProviderConnections,
                original,
            )
            .unwrap();
        assert_eq!(saved.is_some(), lost);
        assert_eq!(
            reopened
                .provider_connections_current_activated_with_dispatch(&gate)
                .unwrap(),
            lost
        );
        let current = reopened.read_native_namespace_current_with_dispatch(
            &gate,
            NativeNamespaceSelection::ProviderConnections,
        );
        if lost {
            assert!(current.is_err());
        } else {
            assert!(current.unwrap().is_none());
        }
    }
}
#[test]
fn missing_original_private_witness_cannot_be_replaced_by_public_startup_shapes() {
    for private in [false, true] {
        let f = Fixture::new();
        let mut owner = f.derive();
        let core = f.core();
        let gate = f.store.dispatch_guard().unwrap();
        let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
        let mut run = f.census(&gate, owner.original).unwrap();
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        let original = if private {
            format!(
                "execution-continuity:footprint:v1:{}",
                hash(b"provider-startup-core")
            )
        } else {
            "provider-startup-core".into()
        };
        assert_eq!(
            c.execute("DELETE FROM commands WHERE command_id=?1", [original])
                .unwrap(),
            1
        );
        drop(c);
        let before = f.counts();
        assert!(f
            .store
            .initialize_empty_provider_connections_from_creation_with_dispatch(
                &gate,
                &base,
                &mut owner,
                &mut run,
                core,
                &guards()
            )
            .is_err());
        assert_eq!(f.counts(), before);
    }
}
