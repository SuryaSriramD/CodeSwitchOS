use super::*;
use serde_json::json;
const KEY: [u8; 32] = [213; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    blobs: BlobStore,
    original: Value,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("cache.db"), &KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
        let original = json!({"conversations":[{"id":Uuid::new_v4(),"projectId":Uuid::new_v4(),"title":"cached source","updatedAt":1,"turns":[{"id":Uuid::new_v4(),"commandId":Uuid::new_v4(),"phase":"interrupted","prompt":"original bytes"}]}]});
        store
            .commit(
                SourceNamespace::Journal.key(),
                0,
                "cache-source",
                &original,
                &[],
            )
            .unwrap();
        let gate = store.dispatch_guard().unwrap();
        store
            .begin_archive_migration(&gate, &"d".repeat(64), 0)
            .unwrap();
        store.step_archive_migration_identities(&gate).unwrap();
        drop(gate);
        Self {
            _dir: dir,
            store,
            blobs,
            original,
        }
    }
    fn owner(&self) -> ArchiveMigrationSourceOwner {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .open_archive_migration_source_owner(&gate, 1)
            .unwrap()
    }
    fn next(&self, owner: &ArchiveMigrationSourceOwner) -> ArchiveNextBodyItem {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .prepare_next_archive_body_item_from_source(&gate, owner)
            .unwrap()
            .unwrap()
    }
    fn quarantine(&self, handle: &ArchiveNextBodyItem) -> Result<ArchiveBodyMigrationReceipt> {
        let gate = self.store.dispatch_guard()?;
        self.store.publish_archive_body_item(
            &gate,
            &self.blobs,
            handle,
            &ArchiveMappedBodyItem::Quarantine(ArchiveBodyQuarantine::NativeValidationRequired),
        )
    }
}
#[test]
fn cached_items_match_uncached_exact_locators_bodies_and_absent_defaults() {
    let f = Fixture::new();
    let owner = f.owner();
    assert_eq!(owner.total_items(), 3);
    let gate = f.store.dispatch_guard().unwrap();
    for ordinal in 0..owner.total_items() {
        let cached = f
            .store
            .open_archive_migration_item_from_source(&gate, &owner, ordinal)
            .unwrap();
        let ordinary = f
            .store
            .open_archive_migration_item(&gate, 1, ordinal)
            .unwrap();
        assert_eq!(cached.source(), ordinary.source());
        assert_eq!(cached.locator(), ordinary.locator());
        assert_eq!(cached.kind(), ordinary.kind());
        assert_eq!(cached.canonical_body(), ordinary.canonical_body());
        f.store
            .validate_archive_migration_item(&gate, &cached)
            .unwrap();
    }
    assert!(f
        .store
        .open_archive_migration_item_from_source(&gate, &owner, 3)
        .is_err());
}
#[test]
fn cached_exact_bytes_do_not_reread_each_item_but_changed_source_blocks_completion() {
    let f = Fixture::new();
    let owner = f.owner();
    let mut changed = f.original.clone();
    changed["conversations"][0]["turns"][0]["prompt"] = json!("modified bytes");
    let original = serde_json::to_string(&f.original).unwrap();
    let modified = serde_json::to_string(&changed).unwrap();
    assert_eq!(original.len(), modified.len());
    f.store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET projection_json=?1 WHERE command_id='cache-source'",
            [&modified],
        )
        .unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let cached = f
        .store
        .open_archive_migration_item_from_source(&gate, &owner, 1)
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(cached.canonical_body().unwrap()).unwrap()["prompt"],
        "original bytes"
    );
    assert!(f.store.open_archive_migration_item(&gate, 1, 1).is_err());
    drop(gate);
    let first = f.next(&owner);
    f.quarantine(&first).unwrap();
    let second = f.next(&owner);
    f.quarantine(&second).unwrap();
    let final_item = f.next(&owner);
    assert!(f.quarantine(&final_item).is_err());
    f.store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET projection_json=?1 WHERE command_id='cache-source'",
            [&original],
        )
        .unwrap();
    let receipt = f.quarantine(&final_item).unwrap();
    assert!(receipt.progress.source_item_scan_complete);
    assert_eq!(receipt.progress.quarantined_items, 3);
}
#[test]
fn changed_mutable_frozen_head_cannot_pass_cached_source_completion() {
    let f = Fixture::new();
    let owner = f.owner();
    for _ in 0..2 {
        let item = f.next(&owner);
        f.quarantine(&item).unwrap();
    }
    let mut changed = f.original.clone();
    changed["conversations"][0]["title"] = json!("edited source");
    assert_eq!(
        serde_json::to_vec(&changed).unwrap().len(),
        serde_json::to_vec(&f.original).unwrap().len()
    );
    f.store
        .lock()
        .unwrap()
        .execute(
            "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
            params![
                serde_json::to_string(&changed).unwrap(),
                SourceNamespace::Journal.key()
            ],
        )
        .unwrap();
    let item = f.next(&owner);
    assert!(f.quarantine(&item).is_err());
}
#[test]
fn cache_owner_does_not_cross_store_freeze_or_accept_missing_source_metadata() {
    let f = Fixture::new();
    let owner = f.owner();
    let other = Fixture::new();
    let gate = other.store.dispatch_guard().unwrap();
    assert!(other
        .store
        .open_archive_migration_item_from_source(&gate, &owner, 0)
        .is_err());
    drop(gate);
    f.store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET request_hash=?1 WHERE command_id='cache-source'",
            ["e".repeat(64)],
        )
        .unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .open_archive_migration_item_from_source(&gate, &owner, 0)
        .is_err());
}
#[test]
fn source_owner_index_preserves_all_map_keys_and_marks_ambiguous_parent_ownership() {
    let project = Uuid::new_v4();
    let conversation = Uuid::new_v4();
    let turn = Uuid::new_v4();
    let request = Uuid::new_v4();
    let handoff = Uuid::new_v4();
    let orphan = Uuid::new_v4();
    let proposal = format!("{turn}:opaque:request/path");
    let missing = format!("{orphan}:opaque");
    let value = json!({"conversations":[{"id":conversation,"projectId":project,"title":"source","updatedAt":1,"turns":[{"id":turn,"commandId":request,"phase":"completed"}]}],"handoffs":{handoff.to_string():{"id":handoff,"projectId":project}},"sourceSettlements":{turn.to_string():{"workingCopy":{"projectId":project}}},"failoverPolicies":{project.to_string():{}},"proposals":{proposal.clone():{},missing.clone():{}}});
    let SourceItemIndex {
        locators,
        turn_owners: owners,
    } = index(&value).unwrap();
    assert_eq!(locators.len(), 8);
    for locator in locators.clone() {
        let selected = items::select_at(
            &value,
            &"a".repeat(64),
            locator,
            locators.len() as u64,
            Some(&owners),
        )
        .unwrap();
        if let ArchiveMigrationItemLocator::Domain { map_key, .. } = &selected.locator {
            if map_key == &proposal {
                assert!(
                    matches!(selected.kind,ArchiveMigrationItemKind::Domain{project_id:Some(p),..} if p==project)
                );
            }
            if map_key == &missing {
                assert!(matches!(
                    selected.kind,
                    ArchiveMigrationItemKind::Domain {
                        project_id: None,
                        record_id: None,
                        ..
                    }
                ));
            }
        }
    }
    let mut ambiguous = value.clone();
    let duplicate = ambiguous["conversations"][0].clone();
    ambiguous["conversations"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    let SourceItemIndex {
        locators,
        turn_owners: owners,
    } = index(&ambiguous).unwrap();
    assert_eq!(owners[&turn], None);
    let locator=locators.iter().find(|locator|matches!(locator,ArchiveMigrationItemLocator::Domain{map_key,..} if map_key==&proposal)).unwrap().clone();
    assert!(items::select_at(
        &ambiguous,
        &"a".repeat(64),
        locator,
        locators.len() as u64,
        Some(&owners)
    )
    .is_err());
}
