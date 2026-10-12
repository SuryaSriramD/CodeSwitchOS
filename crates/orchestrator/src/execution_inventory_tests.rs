//! Actual fresh core original ownership, exact historical recipe proof, and
//! legacy duplicate compatibility. These observations authorize no native work.
use super::*;
use codeswitch_storage::{InventoryDisposition, InventoryRecordKind};
const DB_KEY: [u8; 32] = [245; 32];
fn events(store: &Store, command: &str) -> Vec<NewEvent> {
    store
        .load_command_evidence(KEY, command)
        .unwrap()
        .unwrap()
        .events
        .into_iter()
        .map(|v| NewEvent::new(v.project_id, v.kind, v.payload))
        .collect()
}
fn inventory(store: &Store) -> codeswitch_storage::ProjectDeletionInventory {
    store
        .project_deletion_inventory(&Uuid::from_u128(245).to_string())
        .unwrap()
}
#[test]
fn fresh_core_original_inventory_recovers_exactly_after_reopen_without_project_authority() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.db");
    let store = Store::open(&path, &DB_KEY).unwrap();
    let started = ExecutionAuthority::new(&store)
        .begin_core("original-core", 0)
        .unwrap();
    let original = store
        .load_command_projection(KEY, "original-core")
        .unwrap()
        .unwrap();
    let original_events = events(&store, "original-core");
    let expected = inventory(&store);
    let command = expected
        .records
        .iter()
        .find(|v| v.kind == InventoryRecordKind::Command && v.id == "original-core")
        .unwrap();
    assert_eq!(command.disposition, InventoryDisposition::Application);
    assert_eq!(
        command.ownership,
        Some(shared_core_inventory().command.ownership)
    );
    let event = store
        .load_command_evidence(KEY, "original-core")
        .unwrap()
        .unwrap()
        .events[0]
        .sequence;
    assert_eq!(store.event_ownership(event).unwrap(), command.ownership);
    assert!(!expected.domain_coverage_complete);
    assert!(!expected.physical_blob_inventory_complete);
    assert!(!expected.confirmation_available);
    {
        let gate = store.dispatch_guard().unwrap();
        let witness = store
            .observe_inventoried_commit_with_dispatch(
                &gate,
                KEY,
                0,
                "original-core",
                &original,
                &original_events,
                &[],
                &shared_core_inventory(),
            )
            .unwrap();
        store
            .validate_guarded_commit_witness(&gate, &witness)
            .unwrap();
    }
    let duplicate = ExecutionAuthority::new(&store)
        .begin_core("original-core", 0)
        .unwrap();
    assert!(duplicate.receipt.duplicate);
    assert_eq!(duplicate.receipt.snapshot, started.receipt.snapshot);
    assert_eq!(inventory(&store), expected);
    drop(store);
    let reopened = Store::open(&path, &DB_KEY).unwrap();
    let duplicate = ExecutionAuthority::new(&reopened)
        .begin_core("original-core", 0)
        .unwrap();
    assert!(duplicate.receipt.duplicate);
    assert_eq!(duplicate.receipt.snapshot, started.receipt.snapshot);
    assert_eq!(inventory(&reopened), expected);
    {
        let gate = reopened.dispatch_guard().unwrap();
        reopened
            .observe_inventoried_commit_with_dispatch(
                &gate,
                KEY,
                0,
                "original-core",
                &original,
                &original_events,
                &[],
                &shared_core_inventory(),
            )
            .unwrap();
    }
    ExecutionAuthority::new(&reopened)
        .begin_core("replacement-core", 1)
        .unwrap();
    assert!(ExecutionAuthority::new(&reopened)
        .begin_core("original-core", 0)
        .is_err());
    let gate = reopened.dispatch_guard().unwrap();
    // The old exact original still proves history after its visible head moves.
    let witness = reopened
        .observe_inventoried_commit_with_dispatch(
            &gate,
            KEY,
            0,
            "original-core",
            &original,
            &original_events,
            &[],
            &shared_core_inventory(),
        )
        .unwrap();
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.pragma_update(None, "key", format!("x'{}'", "f5".repeat(DB_KEY.len())))
        .unwrap();
    raw.pragma_update(None, "foreign_keys", false).unwrap();
    let footprint = format!(
        "execution-continuity:footprint:v1:{:x}",
        Sha256::digest(b"original-core")
    );
    assert_eq!(
        raw.execute("DELETE FROM commands WHERE command_id=?1", [footprint])
            .unwrap(),
        1
    );
    assert!(reopened
        .validate_guarded_commit_witness(&gate, &witness)
        .is_err());
}
#[test]
fn legacy_core_duplicate_retains_its_uninventoried_native_recipe() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("core.db"), &DB_KEY).unwrap();
    let command = "legacy-native-core";
    let instance = Uuid::new_v4();
    let snapshot = ExecutionSnapshot {
        revision: 1,
        core_instance: Some(instance),
        core_generation: 1,
        ..Default::default()
    };
    let value = serde_json::to_value(StoredExecution {
        snapshot: snapshot.clone(),
        digest: digest(&("beginCore", command, 0u64)).unwrap(),
    })
    .unwrap();
    let events = [NewEvent::new(
        EVENTS,
        "executionAuthorityChanged",
        serde_json::json!({"type":"coreStarted","coreGeneration":1,"coreInstance":instance}),
    )];
    store
        .commit_guarded(KEY, 0, command, &value, &events, &[])
        .unwrap();
    let before = inventory(&store);
    let original = store.load_command_evidence(KEY, command).unwrap().unwrap();
    // Exact owner reads reject an existing event with no authenticated
    // attribution. None means no event exists, not unproven legacy ownership.
    assert!(matches!(
        store.event_ownership(original.events[0].sequence),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    let legacy_event = before
        .records
        .iter()
        .find(|record| {
            record.kind == InventoryRecordKind::Event
                && record.id == original.events[0].sequence.to_string()
        })
        .unwrap();
    assert_eq!(legacy_event.disposition, InventoryDisposition::Unmapped);
    assert!(legacy_event.ownership.is_none());
    let duplicate = ExecutionAuthority::new(&store)
        .begin_core(command, 0)
        .unwrap();
    assert!(duplicate.receipt.duplicate);
    assert_eq!(duplicate.receipt.snapshot, snapshot);
    assert_eq!(
        store.load_command_evidence(KEY, command).unwrap().unwrap(),
        original
    );
    assert_eq!(inventory(&store), before);
    let gate = store.dispatch_guard().unwrap();
    store
        .observe_guarded_commit_with_dispatch(&gate, KEY, 0, command, &value, &events, &[])
        .unwrap();
    assert!(store
        .observe_inventoried_commit_with_dispatch(
            &gate,
            KEY,
            0,
            command,
            &value,
            &events,
            &[],
            &shared_core_inventory()
        )
        .is_err());
}
