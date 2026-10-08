//! Pure native-slot and encoding decisions. No Store, filesystem, backup or
//! live exclusion lease is constructed by these fixtures.
use super::*;
fn record() -> Record {
    let input = super::super::tests::input();
    let mut r = Record {
        format: 1,
        owner: input.owner,
        operation: Uuid::new_v4(),
        preparation: input.inputs.preparation,
        preservation: input.inputs.preservation,
        manifest: input.inputs.manifest,
        directory: input.journal.directory,
        intent_digest: String::new(),
    };
    r.intent_digest = journal::digest(&r).unwrap();
    r
}
#[test]
fn original_slot_blocks_new_uuid_even_without_a_durable_receipt() {
    let slot = InstallCoordinatorSlot::default();
    let original = record().attempt();
    slot.reserve(&original).unwrap();
    let unrelated = record().attempt();
    assert!(slot.reserve(&unrelated).is_err());
    assert_eq!(slot.original().unwrap(), Some(original.clone()));
    slot.require(&original).unwrap();
}
#[test]
fn same_request_cannot_remint_an_operation_or_reconstruct_the_native_slot() {
    let slot = InstallCoordinatorSlot::default();
    let original = record().attempt();
    slot.reserve(&original).unwrap();
    assert!(slot.reserve(&original).is_err());
    for change in 0..3 {
        let mut other = original.clone();
        match change {
            0 => other.operation = Uuid::new_v4(),
            1 => other.core.0 = Uuid::new_v4(),
            _ => other.core.1 += 1,
        }
        assert!(slot.require(&other).is_err());
        assert!(slot.reserve(&other).is_err());
    }
}
#[test]
fn dropping_attempt_data_does_not_release_retained_service_slot() {
    let slot = InstallCoordinatorSlot::default();
    let request = {
        let original = record().attempt();
        slot.reserve(&original).unwrap();
        original.request
    };
    assert_eq!(slot.original().unwrap().unwrap().request, request);
    assert!(slot.reserve(&record().attempt()).is_err());
}
#[test]
fn exact_encoding_binds_operation_native_owner_directory_and_bundle_receipts() {
    let original = record();
    let round: Record = serde_json::from_slice(&serde_json::to_vec(&original).unwrap()).unwrap();
    journal::validate_shape(&round).unwrap();
    assert_eq!(round.receipt(), original.receipt());
    assert!(!round.receipt().replacement_available);
    for change in 0..9 {
        let mut r = original.clone();
        match change {
            0 => r.operation = Uuid::new_v4(),
            1 => r.owner.core_instance = Uuid::new_v4(),
            2 => r.owner.core_generation += 1,
            3 => r.owner.preparation_nonce = Uuid::new_v4(),
            4 => r.owner.preservation_nonce = Uuid::new_v4(),
            5 => r.directory.inode += 1,
            6 => r.manifest.digest = "0".repeat(64),
            7 => r.preparation.intent_digest = "1".repeat(64),
            _ => r.preservation.source.inventory_sha256 = "2".repeat(64),
        }
        assert!(journal::validate_shape(&r).is_err());
        assert_ne!(journal::digest(&r).unwrap(), original.intent_digest);
    }
}
#[test]
fn malformed_and_execution_claiming_records_remain_invalid_when_rehashed() {
    for change in 0..7 {
        let mut r = record();
        match change {
            0 => r.operation = Uuid::nil(),
            1 => r.owner.request_id = Uuid::nil(),
            2 => r.preparation.request_id = Uuid::new_v4(),
            3 => r.preservation.execution_available = true,
            4 => r.preparation.tree = None,
            5 => r.directory.path = "relative".into(),
            _ => r.owner.core_generation = 0,
        }
        r.intent_digest = journal::digest(&r).unwrap();
        assert!(journal::validate_shape(&r).is_err());
    }
}
#[test]
fn serialization_never_constructs_a_lease_and_rejects_extra_authority_fields() {
    let r = record();
    let mut value = serde_json::to_value(&r).unwrap();
    value["leaseAvailable"] = serde_json::json!(true);
    assert!(serde_json::from_value::<Record>(value).is_err());
    let mut r = record();
    r.directory.path = format!("/{}", "x".repeat(4096)).into();
    r.intent_digest = journal::digest(&r).unwrap();
    assert!(journal::validate_shape(&r).is_err());
}
#[test]
fn fixed_original_pair_refuses_one_sided_history_before_request_filtering() {
    let original = record();
    assert!(journal::pair(None, Some(original.clone())).is_err());
    assert!(journal::pair(Some(original.clone()), None).is_err());
    assert!(journal::pair(Some(record()), Some(original)).is_err());
    // This is only the pure pairing decision. Production can reach None only
    // after the fixed command reader rejects retained orphan inventory/commits.
    assert!(journal::pair(None, None).unwrap().is_none());
}
#[test]
fn matching_singleton_pair_retains_original_uuid_operation_and_payload() {
    let original = record();
    let paired = journal::pair(Some(original.clone()), Some(original.clone()))
        .unwrap()
        .unwrap();
    assert_eq!(paired.receipt(), original.receipt());
    let mut changed = original.clone();
    changed.operation = Uuid::new_v4();
    changed.intent_digest = journal::digest(&changed).unwrap();
    assert!(journal::pair(Some(changed), Some(original)).is_err());
}
