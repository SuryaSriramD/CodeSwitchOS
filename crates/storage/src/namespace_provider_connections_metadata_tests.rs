//! Actual encrypted original/backup machinery. Core-shaped fixture records are
//! synthetic metadata only; desktop tests supply the actual unpublished owner.
use super::*;
use std::os::unix::fs::PermissionsExt;
const SECRET: [u8; 32] = [219; 32];
struct Fixture {
    root: tempfile::TempDir,
    lock: RetainedApplicationLock,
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
        let store = Store::open(root.path().join("projects.db"), &SECRET).unwrap();
        let blobs = BlobStore::open(root.path().join("blobs"), &SECRET).unwrap();
        let gate = store.dispatch_guard().unwrap();
        let creation = store.take_fresh_creation(&gate).unwrap();
        let lease = lock.lease().unwrap();
        let base = store.release_base_with_dispatch(&gate, &lease).unwrap();
        store
            .prepare_release_cohort_enrollment(&gate, base, creation)
            .unwrap()
            .persist(&gate)
            .unwrap();
        drop(gate);
        Self {
            root,
            lock,
            store,
            blobs,
        }
    }
    fn core(&self, revision: u64) -> (Uuid, u64) {
        let id = Uuid::new_v4();
        let command = format!("metadata-core-{revision}");
        let value = serde_json::json!({"snapshot":{"revision":revision,"coreGeneration":revision,"coreInstance":id,"lastWriterGeneration":0,"runs":{}},"digest":hash(&serde_json::to_vec(&("beginCore",&command,revision-1)).unwrap())});
        let inventory = CommitInventory {
            primary: app(),
            command: app(),
            companions: Default::default(),
            events: vec![app()],
        };
        self.store.commit_with_inventory(CORE,revision-1,&command,&value,&[NewEvent::new("application:execution","executionAuthorityChanged",serde_json::json!({"type":"coreStarted","coreGeneration":revision,"coreInstance":id}))],&[],&[],&inventory).unwrap();
        (id, revision)
    }
    fn census(
        &self,
        gate: &DispatchGuard<'_>,
        selection: NativeNamespaceSelection,
    ) -> NativeNamespaceCensus {
        let mut census = self
            .store
            .begin_native_namespace_census_with_dispatch(gate, selection, Uuid::new_v4())
            .unwrap();
        for _ in 0..1024 {
            if census.progress().unwrap().complete {
                return census;
            }
            self.store
                .advance_native_namespace_census_with_dispatch(gate, &mut census)
                .unwrap();
        }
        panic!("bounded real metadata source census did not complete")
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn closed_cold_metadata_uses_live_keyed_backup_before_empty_activation() {
    let mut f = Fixture::new();
    f.core(1);
    {
        let gate = f.store.dispatch_guard().unwrap();
        let mut census = f.census(&gate, NativeNamespaceSelection::Admission);
        f.store
            .initialize_empty_admission_with_dispatch(
                &gate,
                &mut census,
                &[ProjectionGuard {
                    key: CORE.into(),
                    expected_revision: 1,
                }],
            )
            .unwrap();
    }
    f.store = Store::open(f.root.path().join("projects.db"), &SECRET).unwrap();
    let core = f.core(2);
    let gate = f.store.dispatch_guard().unwrap();
    let proof = f
        .store
        .prepare_provider_metadata_backup_cut_with_dispatch(&gate, &f.blobs, core)
        .unwrap();
    assert_eq!(proof.core_revision(), 2);
    let mut census = f.census(&gate, NativeNamespaceSelection::ProviderConnections);
    let original = census.original;
    let output = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let destination =
        BackupDestination::open_existing_parent(output.path().join("package")).unwrap();
    let mut source = f
        .store
        .prepare_upgrade_backup(
            &gate,
            UpgradeBackupLocks {
                base: &f.lock,
                selected: None,
            },
            Uuid::new_v4(),
            &destination,
            BackupOptions::default(),
            || {
                proof
                    .revalidate_with_dispatch(&f.store, &gate)
                    .map_err(Into::into)
            },
        )
        .unwrap();
    let verified = source.create_verified().unwrap();
    assert_eq!(verified.conversation_admission_format(), Some(1));
    f.store
        .initialize_empty_provider_connections_with_backup_with_dispatch(
            &gate,
            &mut census,
            &verified,
            &[ProjectionGuard {
                key: CORE.into(),
                expected_revision: 2,
            }],
        )
        .unwrap();
    assert!(proof.revalidate_with_dispatch(&f.store, &gate).is_err());
    assert!(f
        .store
        .provider_connections_current_activated_with_dispatch(&gate)
        .unwrap());
    assert!(f
        .store
        .read_provider_connections_current_with_dispatch(&gate)
        .is_err());
    let receipt = f
        .store
        .read_native_namespace_initialization_with_dispatch(
            &gate,
            NativeNamespaceSelection::ProviderConnections,
            original,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        receipt.projection.value["registry"],
        serde_json::json!({"revision":1,"connections":[]})
    );
    drop(source);
    drop(gate);
    let cold = Store::open(f.root.path().join("projects.db"), &SECRET).unwrap();
    assert!(cold.read_provider_connections_current().is_err());
    let gate = cold.dispatch_guard().unwrap();
    assert_eq!(
        cold.read_native_namespace_initialization_with_dispatch(
            &gate,
            NativeNamespaceSelection::ProviderConnections,
            original
        )
        .unwrap()
        .unwrap()
        .projection,
        receipt.projection
    );
}
#[test]
fn unknown_original_even_with_no_resources_is_not_metadata_settlement() {
    let f = Fixture::new();
    let core = f.core(1);
    f.store
        .commit_with_inventory(
            "unknown.domain.v1",
            0,
            "unknown-original",
            &serde_json::json!({"runs":{},"completed":true}),
            &[],
            &[],
            &[],
            &inventory(),
        )
        .unwrap();
    let before = f.count();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .prepare_provider_metadata_backup_cut_with_dispatch(&gate, &f.blobs, core)
        .is_err());
    assert_eq!(f.count(), before);
}
#[test]
fn wrong_core_blob_and_ninth_original_refuse_without_writes() {
    let f = Fixture::new();
    let core = f.core(1);
    let gate = f.store.dispatch_guard().unwrap();
    let before = f.count();
    assert!(f
        .store
        .prepare_provider_metadata_backup_cut_with_dispatch(&gate, &f.blobs, (Uuid::new_v4(), 1))
        .is_err());
    let proof = f
        .store
        .prepare_provider_metadata_backup_cut_with_dispatch(&gate, &f.blobs, core)
        .unwrap();
    let blob = f.blobs.put(b"retained unknown content").unwrap();
    assert!(blob.size > 0);
    assert!(proof.revalidate_with_dispatch(&f.store, &gate).is_err());
    assert!(f
        .store
        .prepare_provider_metadata_backup_cut_with_dispatch(&gate, &f.blobs, core)
        .is_err());
    assert_eq!(f.count(), before);
    drop(gate);
    let f = Fixture::new();
    let mut core = f.core(1);
    for revision in 2..=7 {
        core = f.core(revision);
    }
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .prepare_provider_metadata_backup_cut_with_dispatch(&gate, &f.blobs, core)
        .unwrap();
    drop(gate);
    let core = f.core(8);
    let before = f.count();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .prepare_provider_metadata_backup_cut_with_dispatch(&gate, &f.blobs, core)
        .is_err());
    assert_eq!(f.count(), before);
}
#[test]
fn deleted_private_original_and_untracked_physical_survivor_refuse() {
    for private in [true, false] {
        let f = Fixture::new();
        let core = f.core(1);
        let gate = f.store.dispatch_guard().unwrap();
        let proof = f
            .store
            .prepare_provider_metadata_backup_cut_with_dispatch(&gate, &f.blobs, core)
            .unwrap();
        let c = f.store.lock().unwrap();
        if private {
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            assert_eq!(
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [format!(
                        "execution-continuity:footprint:v1:{}",
                        hash(b"metadata-core-1")
                    )]
                )
                .unwrap(),
                1
            );
        } else {
            c.execute("INSERT INTO projections(projection_key,revision,value_json) VALUES('unknown-survivor',1,'{}')",[]).unwrap();
        }
        drop(c);
        let before = f.count();
        assert!(proof.revalidate_with_dispatch(&f.store, &gate).is_err());
        assert!(f
            .store
            .prepare_provider_metadata_backup_cut_with_dispatch(&gate, &f.blobs, core)
            .is_err());
        assert_eq!(f.count(), before);
    }
}
