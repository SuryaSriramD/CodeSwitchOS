use super::*;
use serde_json::json;

const P: &str = "00000000-0000-4000-8000-000000000001";
const Q: &str = "00000000-0000-4000-8000-000000000002";

fn fixture(count: usize) -> (tempfile::TempDir, Store) {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(d.path().join("page-cache.db"), &[53; 32]).unwrap();
    let mut inventory = CommitInventory::project(P, 0);
    inventory.primary.resources = (0..count)
        .map(|n| InventoryResource {
            kind: InventoryResourceKind::Blob,
            identity: format!("{n:064x}"),
            bytes: Some(8 * 1024 * 1024),
        })
        .collect();
    inventory.command = inventory.primary.clone();
    // Deliberately use the same textual identity for different record kinds.
    inventory.command.ownership = InventoryOwnership::project(Q);
    s.commit_with_inventory(
        "same-id",
        0,
        "same-id",
        &json!({"synthetic":"x".repeat(4096)}),
        &[],
        &[],
        &[],
        &inventory,
    )
    .unwrap();
    (d, s)
}
fn reference_state() -> State {
    State {
        phase: InventoryScanPhase::References,
        cursor: Default::default(),
        page: 0,
        totals: Default::default(),
        digest: String::new(),
        pending: None,
    }
}

#[test]
fn reference_pages_authenticate_once_per_record_but_keep_all_edge_facts_and_charges() {
    let (_d, s) = fixture(24);
    let whole = s.project_deletion_inventory(P).unwrap();
    let mut c = s.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut state = reference_state();
    let mut budget = ReadBudget::new();
    let mut facts = Sha256::new();
    let mut resources = Vec::new();
    let mut references = Vec::new();
    assert!(read_references(
        &tx,
        &mut state,
        128,
        &mut budget,
        &mut facts,
        &mut resources,
        &mut references,
    )
    .unwrap());
    finish_resource(&mut state, &mut resources).unwrap();
    assert_eq!(budget.reference_record_reads, 2);
    assert_eq!(state.totals.resource_references, 48);
    assert_eq!(state.totals.resources, 24);
    assert_eq!(resources, whole.resources);

    // Reproduce the pre-cache probe/attribution path for every actual edge.
    // Compare logical work and facts, not an elapsed-time threshold.
    let mut original_budget = ReadBudget::new();
    let mut original_facts = Sha256::new();
    let mut original_references = Vec::new();
    let mut statement = tx.prepare("SELECT resource_kind,resource_id,record_kind,record_id,reference_json FROM data_inventory_references ORDER BY resource_kind,resource_id,record_kind,record_id").unwrap();
    let mut rows = statement.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        row_fact(row, 5, &mut original_budget, &mut original_facts).unwrap();
        let kind = parse_kind(&bounded_text(row, 2, 16).unwrap()).unwrap();
        let id = bounded_text(row, 3, 256).unwrap();
        assert!(record_hash(&tx, kind, &id, &mut original_budget)
            .unwrap()
            .is_some());
        let ownership = attribution(&tx, kind, &id, &mut original_budget)
            .unwrap()
            .1
            .unwrap()
            .ownership;
        original_references.push(InventoryResourceReference {
            resource: serde_json::from_str(&bounded_text(row, 4, 1024).unwrap()).unwrap(),
            record_kind: kind,
            record_id: id,
            ownership: Some(ownership),
        });
    }
    assert_eq!(references, original_references);
    assert_eq!(facts.finalize(), original_facts.finalize());
    assert_eq!(budget.bytes, original_budget.bytes);
    drop(rows);
    drop(statement);

    // A new call/page reauthenticates both records. No cache survives the page.
    let mut state = reference_state();
    let mut paged_references = Vec::new();
    let mut paged_resources = Vec::new();
    for _ in 0..3 {
        let mut page_budget = ReadBudget::new();
        assert!(!read_references(
            &tx,
            &mut state,
            16,
            &mut page_budget,
            &mut Sha256::new(),
            &mut paged_resources,
            &mut paged_references,
        )
        .unwrap());
        assert_eq!(page_budget.reference_record_reads, 2);
    }
    let mut empty_budget = ReadBudget::new();
    assert!(read_references(
        &tx,
        &mut state,
        16,
        &mut empty_budget,
        &mut Sha256::new(),
        &mut paged_resources,
        &mut paged_references,
    )
    .unwrap());
    assert_eq!(empty_budget.reference_record_reads, 0);
    finish_resource(&mut state, &mut paged_resources).unwrap();
    assert_eq!(paged_references, references);
    assert_eq!(paged_resources, resources);
}

#[test]
fn reference_cache_hits_preserve_byte_splits_first_row_errors_and_deadlines() {
    let (_d, s) = fixture(2);
    let mut c = s.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut cache = ReferencePageCache::default();
    let mut budget = ReadBudget::new();
    let kind = InventoryRecordKind::Projection;
    let value = cache.read(&tx, kind, "same-id", &mut budget).unwrap();
    let charge = budget.bytes;
    assert!(charge > 0);
    assert_eq!(
        cache.read(&tx, kind, "same-id", &mut budget).unwrap(),
        value
    );
    assert_eq!(budget.bytes, charge * 2);
    assert_eq!(budget.reference_record_reads, 1);

    let mut state = reference_state();
    let mut facts = Sha256::new();
    let initial_facts = facts.clone().finalize();
    budget.bytes = READ_BYTES - charge + 1;
    assert!(bounded_row(
        &mut state,
        &mut budget,
        &mut facts,
        1,
        |state, budget, facts| {
            state.cursor[0] = "must-not-commit".into();
            facts.update(b"must-not-commit");
            cache.read(&tx, kind, "same-id", budget)
        }
    )
    .unwrap()
    .is_none());
    assert!(budget.byte_limit_reached);
    assert!(state.cursor[0].is_empty());
    assert_eq!(facts.clone().finalize(), initial_facts);
    assert_eq!(budget.reference_record_reads, 1);

    let mut first = ReadBudget::new();
    first.bytes = READ_BYTES - charge + 1;
    assert!(matches!(
        bounded_row(&mut state, &mut first, &mut facts, 0, |_, budget, _| {
            cache.read(&tx, kind, "same-id", budget)
        }),
        Err(Error::InvalidInput)
    ));
    assert!(first.byte_limit_reached);
    let mut expired = ReadBudget::new();
    expired.deadline = Instant::now();
    assert!(matches!(
        bounded_row(&mut state, &mut expired, &mut facts, 1, |_, budget, _| {
            cache.read(&tx, kind, "same-id", budget)
        }),
        Err(Error::InvalidInput)
    ));
    assert!(!expired.byte_limit_reached);
    assert_eq!(expired.bytes, 0);
}

#[test]
fn reference_cache_separates_kinds_and_records_and_bounds_retained_results() {
    let (_d, s) = fixture(1);
    s.commit_with_inventory(
        "other",
        0,
        "other-origin",
        &json!({}),
        &[],
        &[],
        &[],
        &CommitInventory::project(Q, 0),
    )
    .unwrap();
    let mut c = s.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut cache = ReferencePageCache::default();
    let mut budget = ReadBudget::new();
    for (kind, id, project) in [
        (InventoryRecordKind::Projection, "same-id", P),
        (InventoryRecordKind::Command, "same-id", Q),
        (InventoryRecordKind::Projection, "other", Q),
        (InventoryRecordKind::Command, "other-origin", Q),
    ] {
        assert_eq!(
            cache.read(&tx, kind, id, &mut budget).unwrap().ownership,
            Some(InventoryOwnership::project(project))
        );
    }
    assert_eq!(budget.reference_record_reads, 4);
    // Distinct absent IDs cannot accumulate an unbounded in-page cache either.
    for n in 0..REFERENCE_PAGE_CACHE_LIMIT + 1 {
        let value = cache
            .read(
                &tx,
                InventoryRecordKind::Projection,
                &format!("absent-{n}"),
                &mut budget,
            )
            .unwrap();
        assert!(value.orphan && value.ownership.is_none());
        assert!(cache.entries.len() <= REFERENCE_PAGE_CACHE_LIMIT);
    }
    let before = budget.reference_record_reads;
    assert!(
        cache
            .read(
                &tx,
                InventoryRecordKind::Projection,
                "absent-0",
                &mut budget
            )
            .unwrap()
            .orphan
    );
    assert_eq!(budget.reference_record_reads, before + 1);
    let before_bytes = budget.bytes;
    assert!(
        cache
            .read(
                &tx,
                InventoryRecordKind::Projection,
                "absent-0",
                &mut budget
            )
            .unwrap()
            .orphan
    );
    assert_eq!(budget.bytes, before_bytes);
    budget.deadline = Instant::now();
    assert!(matches!(
        cache.read(
            &tx,
            InventoryRecordKind::Projection,
            "absent-0",
            &mut budget
        ),
        Err(Error::InvalidInput)
    ));
}

#[test]
fn reference_cache_does_not_cache_partial_authentication_or_reference_overflow() {
    for corruption in ["owners", "malformed-reference", "overflow"] {
        let count = if corruption == "overflow" {
            RECORD_RESOURCE_LIMIT
        } else {
            2
        };
        let (_d, s) = fixture(count);
        let mut c = s.lock().unwrap();
        match corruption {
            "owners" => {
                c.execute("UPDATE data_inventory_records SET ownership_json='{}' WHERE record_kind='projection'", []).unwrap();
            }
            "malformed-reference" => {
                c.execute("UPDATE data_inventory_references SET reference_json='{}' WHERE record_kind='projection' AND resource_id=?1", [format!("{:064x}", 0)]).unwrap();
            }
            _ => {
                let extra = InventoryResource {
                    kind: InventoryResourceKind::Blob,
                    identity: format!("{:064x}", count),
                    bytes: Some(8 * 1024 * 1024),
                };
                c.execute("INSERT INTO data_inventory_references(record_kind,record_id,resource_kind,resource_id,reference_json) VALUES('projection','same-id','blob',?1,?2)", params![extra.identity, serde_json::to_string(&extra).unwrap()]).unwrap();
            }
        }
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        let mut cache = ReferencePageCache::default();
        for _ in 0..2 {
            let mut budget = ReadBudget::new();
            assert!(
                cache
                    .read(&tx, InventoryRecordKind::Projection, "same-id", &mut budget)
                    .is_err(),
                "{corruption}"
            );
            assert!(cache.entries.is_empty());
            assert_eq!(budget.reference_record_reads, 0);
        }
    }
}

#[test]
fn cached_orphans_unmapped_and_stale_results_remain_unverified_per_edge() {
    let (_d, s) = fixture(2);
    s.commit("unmapped", 0, "unmapped-command", &json!({}), &[])
        .unwrap();
    let mut c = s.lock().unwrap();
    // Keep SQL foreign keys intact while describing a now-absent domain row.
    c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) SELECT record_kind,'absent',origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE record_kind='projection' AND record_id='same-id'", []).unwrap();
    c.execute("INSERT INTO data_inventory_references(record_kind,record_id,resource_kind,resource_id,reference_json) SELECT record_kind,'absent',resource_kind,resource_id,reference_json FROM data_inventory_references WHERE record_kind='projection' AND record_id='same-id'", []).unwrap();
    c.execute(
        "UPDATE projections SET value_json='{}' WHERE projection_key='same-id'",
        [],
    )
    .unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut state = reference_state();
    let mut budget = ReadBudget::new();
    let mut resources = Vec::new();
    let mut references = Vec::new();
    assert!(read_references(
        &tx,
        &mut state,
        128,
        &mut budget,
        &mut Sha256::new(),
        &mut resources,
        &mut references
    )
    .unwrap());
    finish_resource(&mut state, &mut resources).unwrap();
    assert_eq!(budget.reference_record_reads, 3);
    assert_eq!(state.totals.orphans, 2);
    assert_eq!(state.totals.resource_references, 6);
    assert!(references
        .iter()
        .filter(|r| r.record_kind == InventoryRecordKind::Projection)
        .all(|r| r.ownership.is_none()));
    assert!(references
        .iter()
        .filter(|r| r.record_kind == InventoryRecordKind::Command)
        .all(|r| r.ownership == Some(InventoryOwnership::project(Q))));
    assert_eq!(resources.len(), 2);
    assert!(resources
        .iter()
        .all(|r| r.shared && !r.ownership_coverage_complete && r.reference_count == 3));

    let mut cache = ReferencePageCache::default();
    let mut unmapped_budget = ReadBudget::new();
    let value = cache
        .read(
            &tx,
            InventoryRecordKind::Projection,
            "unmapped",
            &mut unmapped_budget,
        )
        .unwrap();
    assert_eq!(
        value,
        ReferenceOwnership {
            orphan: false,
            ownership: None
        }
    );
    let charge = unmapped_budget.bytes;
    assert_eq!(
        cache
            .read(
                &tx,
                InventoryRecordKind::Projection,
                "unmapped",
                &mut unmapped_budget
            )
            .unwrap(),
        value
    );
    assert_eq!(unmapped_budget.bytes, charge * 2);
    assert_eq!(unmapped_budget.reference_record_reads, 1);
}

#[test]
fn reference_page_results_cannot_survive_record_proof_or_reference_changes() {
    for change in ["record", "owners", "reference", "proof"] {
        let (_d, s) = fixture(2);
        let mut scan = s.begin_deletion_inventory(P).unwrap();
        loop {
            let page = scan.next_page(2).unwrap();
            if page.phase == InventoryScanPhase::References {
                assert_eq!(page.resource_references.len(), 2);
                break;
            }
            assert!(!page.complete);
        }
        {
            let c = s.lock().unwrap();
            match change {
                "record" => {
                    c.execute(
                        "UPDATE projections SET value_json='{}' WHERE projection_key='same-id'",
                        [],
                    )
                    .unwrap();
                }
                "owners" => {
                    c.execute("UPDATE data_inventory_records SET ownership_json='{}' WHERE record_kind='projection'", []).unwrap();
                }
                "reference" => {
                    c.execute("UPDATE data_inventory_references SET reference_json='{}' WHERE record_kind='projection' AND resource_id=?1", [format!("{:064x}", 0)]).unwrap();
                }
                _ => {
                    c.execute("UPDATE data_inventory_commits SET inventory_json='{}' WHERE command_id='same-id'", []).unwrap();
                }
            }
        }
        assert!(matches!(scan.next_page(1), Err(Error::IntegrityFailed)));
        assert!(matches!(scan.next_page(1), Err(Error::InvalidInput)));
        let mut c = s.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        let mut cache = ReferencePageCache::default();
        let result = cache.read(
            &tx,
            InventoryRecordKind::Projection,
            "same-id",
            &mut ReadBudget::new(),
        );
        if change == "record" {
            assert_eq!(
                result.unwrap(),
                ReferenceOwnership {
                    orphan: false,
                    ownership: None
                }
            );
        } else {
            assert!(result.is_err(), "{change}");
            assert!(cache.entries.is_empty());
        }
    }
}
