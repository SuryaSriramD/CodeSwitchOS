use super::*;
use serde_json::json;
const P: &str = "00000000-0000-4000-8000-000000000001";
const Q: &str = "00000000-0000-4000-8000-000000000002";
fn fixture() -> (tempfile::TempDir, Store) {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(d.path().join("inventory.db"), &[46; 32]).unwrap();
    (d, s)
}
fn events() -> Vec<NewEvent> {
    vec![NewEvent::new(
        P,
        "text",
        json!({"text":"synthetic paragraph"}),
    )]
}
fn save(s: &Store, key: &str, id: &str, p: &str) -> CommitResult {
    s.commit_with_inventory(
        key,
        0,
        id,
        &json!({"synthetic":true}),
        &events(),
        &[],
        &[],
        &CommitInventory::project(p, 1),
    )
    .unwrap()
}

// Generated continuity receipts are application-owned routing/content evidence;
// test their exact set separately from the original domain attribution.
fn original_records<'a>(
    view: &'a ProjectDeletionInventory,
    commands: &[&str],
) -> Vec<&'a InventoryRecordSummary> {
    let mut expected = BTreeSet::from([
        (
            InventoryRecordKind::Projection,
            "execution.continuity.anchor.v1".to_owned(),
        ),
        (
            InventoryRecordKind::Command,
            "execution-continuity:anchor:v1".to_owned(),
        ),
    ]);
    if !commands.is_empty() {
        expected.insert((
            InventoryRecordKind::Projection,
            "execution.continuity.head.v1".into(),
        ));
    }
    for command in commands {
        let hash = hex::encode(Sha256::digest(command.as_bytes()));
        expected.insert((
            InventoryRecordKind::Projection,
            format!("execution.continuity.footprint.v1.{hash}"),
        ));
        expected.insert((
            InventoryRecordKind::Command,
            format!("execution-continuity:footprint:v1:{hash}"),
        ));
        expected.insert((
            InventoryRecordKind::Command,
            format!("execution-continuity:receipt:v1:{hash}"),
        ));
    }
    let mut observed = BTreeSet::new();
    let mut originals = Vec::new();
    for record in &view.records {
        if expected.contains(&(record.kind, record.id.clone())) {
            assert_eq!(
                record.ownership,
                Some(InventoryOwnership {
                    application: true,
                    projects: vec![]
                })
            );
            assert_eq!(record.disposition, InventoryDisposition::Application);
            assert!(observed.insert((record.kind, record.id.clone())));
        } else {
            originals.push(record);
        }
    }
    assert_eq!(observed, expected);
    originals
}

#[test]
fn owned_rows_and_derived_search_outbox_are_covered_but_never_deletion_authority() {
    let (_d, s) = fixture();
    save(&s, "first", "command", P);
    let p = s.project_deletion_inventory(P).unwrap();
    let originals = original_records(&p, &["command"]);
    assert_eq!(originals.len(), 3);
    assert_eq!(p.records.len(), 9);
    assert_eq!(p.auxiliary_rows, 2);
    assert_eq!(p.unmapped_records, 0);
    assert!(p.sql_mapping_complete);
    assert!(originals
        .iter()
        .all(|r| r.disposition == InventoryDisposition::ProjectExclusive));
    assert!(
        !p.domain_coverage_complete
            && !p.confirmation_available
            && !p.live_work_settled
            && !p.physical_blob_inventory_complete
    );
    let mut preimage = p.clone();
    preimage.digest.clear();
    assert_eq!(
        p.digest,
        hex::encode(Sha256::digest(serde_json::to_vec(&preimage).unwrap()))
    );
}
#[test]
fn legacy_rows_stay_visible_and_unmapped_without_inferred_uuid_ownership() {
    let (_d, s) = fixture();
    s.commit("history", 0, "old", &json!({"projectId":P}), &events())
        .unwrap();
    let p = s.project_deletion_inventory(P).unwrap();
    assert_eq!(p.unmapped_records, 3);
    assert!(!p.sql_mapping_complete);
    let originals = original_records(&p, &["old"]);
    assert_eq!(originals.len(), 3);
    assert!(originals.iter().all(|r| r.ownership.is_none()));
}
#[test]
fn shared_blob_references_include_immutable_receipts_across_projects() {
    let (d, s) = fixture();
    let blobs = BlobStore::open(d.path().join("blobs"), &[46; 32]).unwrap();
    let b = blobs.put(b"shared synthetic history").unwrap();
    for (p, key, cmd) in [(P, "a", "ca"), (Q, "b", "cb")] {
        let mut i = CommitInventory::project(p, 0);
        i.primary.resources = vec![InventoryResource::blob(&b)];
        i.command.resources = i.primary.resources.clone();
        s.commit_with_inventory(key, 0, cmd, &json!({"blob":b}), &[], &[], &[], &i)
            .unwrap();
    }
    let p = s.project_deletion_inventory(P).unwrap();
    assert_eq!(p.resources.len(), 1);
    assert!(p.resources[0].shared);
    assert_eq!(p.resources[0].referenced_by_projects, [P, Q]);
    assert_eq!(p.resources[0].reference_count, 4);
    assert_eq!(blobs.get(&b).unwrap(), b"shared synthetic history");
    assert!(s.load_command_evidence("b", "cb").unwrap().is_some());
}
#[test]
fn unclassified_overwrite_invalidates_head_mapping_but_not_old_receipt() {
    let (_d, s) = fixture();
    save(&s, "head", "one", P);
    let original = s.load_command_evidence("head", "one").unwrap().unwrap();
    s.commit("head", 1, "two", &json!({"projectId":Q}), &[])
        .unwrap();
    let p = s.project_deletion_inventory(P).unwrap();
    assert_eq!(p.unmapped_records, 2);
    assert_eq!(
        s.load_command_evidence("head", "one").unwrap().unwrap(),
        original
    );
    assert_eq!(
        p.records
            .iter()
            .find(|r| r.kind == InventoryRecordKind::Projection && r.id == "head")
            .unwrap()
            .disposition,
        InventoryDisposition::Unmapped
    );
}
#[test]
fn exact_retry_is_read_only_and_changed_ownership_or_resource_rejects() {
    let (_d, s) = fixture();
    let i = CommitInventory::project(P, 1);
    let data = json!({"synthetic":true});
    save(&s, "head", "one", P);
    let before = s.project_deletion_inventory(P).unwrap();
    assert!(
        s.commit_with_inventory("head", 0, "one", &data, &events(), &[], &[], &i)
            .unwrap()
            .duplicate
    );
    assert_eq!(before, s.project_deletion_inventory(P).unwrap());
    assert!(matches!(
        s.commit_with_inventory(
            "head",
            0,
            "one",
            &data,
            &events(),
            &[],
            &[],
            &CommitInventory::project(Q, 1)
        ),
        Err(Error::IdempotencyConflict)
    ));
    let mut different = i;
    different.primary.resources.push(InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity: "volume-unknown".into(),
        bytes: None,
    });
    assert!(matches!(
        s.commit_with_inventory("head", 0, "one", &data, &events(), &[], &[], &different),
        Err(Error::IdempotencyConflict)
    ));
}
#[test]
fn wrong_companion_event_scope_and_noncanonical_owners_reject_before_writes() {
    let (_d, s) = fixture();
    let before = s.project_deletion_inventory(P).unwrap();
    assert!(original_records(&before, &[]).is_empty());
    let update = ProjectionUpdate {
        key: "other".into(),
        expected_revision: 0,
        value: json!({}),
    };
    let i = CommitInventory::project(P, 0);
    assert!(s
        .commit_with_inventory("head", 0, "one", &json!({}), &[], &[update], &[], &i)
        .is_err());
    assert!(s
        .commit_with_inventory("head", 0, "one", &json!({}), &events(), &[], &[], &i)
        .is_err());
    let mut i = i;
    i.primary.ownership.projects = vec![Q.into(), P.into()];
    assert!(s
        .commit_with_inventory("head", 0, "one", &json!({}), &[], &[], &[], &i)
        .is_err());
    assert_eq!(s.project_deletion_inventory(P).unwrap(), before);
}
#[test]
fn projection_command_event_and_inventory_rollback_atomically_before_commit() {
    let (_d, s) = fixture();
    let before = s.project_deletion_inventory(P).unwrap();
    assert!(original_records(&before, &[]).is_empty());
    let gate = s.dispatch_guard().unwrap();
    let i = CommitInventory::project(P, 1);
    let e = s.commit_observed_with_inventory(
        &gate,
        "head",
        0,
        "one",
        &json!({}),
        &events(),
        &[],
        &[],
        Some(&i),
        |point| {
            if point == observation::CommitBoundary::BeforeCommit {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        },
    );
    assert!(e.is_err());
    drop(gate);
    let p = s.project_deletion_inventory(P).unwrap();
    assert_eq!(p, before);
    assert_eq!(p.inventory_commit_records, 1);
    assert_eq!(p.auxiliary_rows, 0);
}
#[test]
fn post_commit_lost_ack_and_reopen_recover_exact_inventory_without_rewriting() {
    let (d, s) = fixture();
    let i = CommitInventory::project(P, 1);
    let gate = s.dispatch_guard().unwrap();
    let e = s.commit_observed_with_inventory(
        &gate,
        "head",
        0,
        "one",
        &json!({}),
        &events(),
        &[],
        &[],
        Some(&i),
        |point| {
            if point == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        },
    );
    assert!(e.is_err());
    drop(gate);
    let before = s.project_deletion_inventory(P).unwrap();
    drop(s);
    let s = Store::open(d.path().join("inventory.db"), &[46; 32]).unwrap();
    assert!(
        s.commit_with_inventory("head", 0, "one", &json!({}), &events(), &[], &[], &i)
            .unwrap()
            .duplicate
    );
    assert_eq!(before, s.project_deletion_inventory(P).unwrap());
}
#[test]
fn changed_row_is_stale_and_changed_attribution_cannot_claim_another_project() {
    let (_d, s) = fixture();
    save(&s, "head", "one", P);
    s.lock()
        .unwrap()
        .execute(
            "UPDATE projections SET value_json='{}' WHERE projection_key='head'",
            [],
        )
        .unwrap();
    let p = s.project_deletion_inventory(P).unwrap();
    assert_eq!(p.stale_records, 1);
    assert!(!p.sql_mapping_complete);
    s.lock()
        .unwrap()
        .execute(
            "UPDATE data_inventory_records SET ownership_json=?1 WHERE record_kind='command'",
            [serde_json::to_string(&InventoryOwnership::project(Q)).unwrap()],
        )
        .unwrap();
    assert!(s.project_deletion_inventory(P).is_err());
}
#[test]
fn altered_resource_mapping_is_rejected_against_original_command_claim() {
    let (_d, s) = fixture();
    save(&s, "head", "one", P);
    let r = InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity: "injected".into(),
        bytes: None,
    };
    s.lock().unwrap().execute("INSERT INTO data_inventory_references VALUES('command','one','managedResource','injected',?1)",[serde_json::to_string(&r).unwrap()]).unwrap();
    assert!(s.project_deletion_inventory(P).is_err());
}
#[test]
fn acknowledged_outbox_changes_preview_hash_without_losing_event_ownership() {
    let (_d, s) = fixture();
    save(&s, "head", "one", P);
    let before = s.project_deletion_inventory(P).unwrap();
    let proof = s.load_command_evidence("head", "one").unwrap().unwrap();
    assert!(s.acknowledge_outbox(&proof.events[0].id).unwrap());
    let after = s.project_deletion_inventory(P).unwrap();
    assert!(after.sql_mapping_complete);
    assert_ne!(before.digest, after.digest);
    assert_eq!(before.records, after.records);
}
#[test]
fn orphan_or_altered_search_rows_are_not_accepted_as_complete_coverage() {
    let (_d, s) = fixture();
    save(&s, "head", "one", P);
    s.lock()
        .unwrap()
        .execute("UPDATE event_search SET body='other'", [])
        .unwrap();
    assert!(s.project_deletion_inventory(P).is_err());
}
#[test]
fn migration_and_restore_preserve_legacy_receipts_without_inventing_inventory() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("old.db");
    let key = [47; 32];
    let proof = {
        let fixture = crate::commit_engine::legacy_fixture::LegacyFixture::new(&path, &key, 2);
        fixture.commit("old", 0, "legacy", &json!({"projectId":P}), &events());
        let old = fixture.finish();
        let proof = old.load_command_evidence("old", "legacy").unwrap();
        drop(old);
        proof
    };
    let s = Store::open(&path, &key).unwrap();
    assert_eq!(proof, s.load_command_evidence("old", "legacy").unwrap());
    assert!(
        s.commit("old", 0, "legacy", &json!({"projectId":P}), &events())
            .unwrap()
            .duplicate
    );
    let backup = d.path().join("backup");
    s.backup_to(&backup).unwrap();
    let r = Store::restore_from(&backup, d.path().join("restored"), &key).unwrap();
    assert_eq!(proof, r.load_command_evidence("old", "legacy").unwrap());
    assert_eq!(r.project_deletion_inventory(P).unwrap().unmapped_records, 3);
}
#[test]
fn bounded_writer_rejects_escaped_metadata_without_a_full_second_buffer() {
    let mut sink = CountWriter(0);
    let oversized = "\\".repeat(METADATA_BYTES);
    assert!(serde_json::to_writer(&mut sink, &oversized).is_err());
    assert!(sink.0 <= METADATA_BYTES);
    let mut sink = CountWriter(0);
    assert!(sink.write(&vec![0; METADATA_BYTES + 1]).is_err());
    assert_eq!(sink.0, 0);
}
fn stale_projection_origin_is_rejected(target: &str) {
    let (_d, s) = fixture();
    for (revision, project, command) in [(0, P, "first"), (1, Q, "second")] {
        let mut inventory = CommitInventory::project(project, 0);
        inventory
            .companions
            .insert("companion".into(), InventoryAttribution::project(project));
        s.commit_with_inventory(
            "head",
            revision,
            command,
            &json!({"project":project}),
            &[],
            &[ProjectionUpdate {
                key: "companion".into(),
                expected_revision: revision,
                value: json!({"project":project}),
            }],
            &[],
            &inventory,
        )
        .unwrap();
    }
    let original = s.load_command_evidence("head", "first").unwrap();
    let before = s.load_projection(target).unwrap();
    // Only advisory attribution is replaced; actual B bytes/revision and the
    // mutable content hash remain current. A's old immutable receipt is valid.
    s.lock().unwrap().execute(
        "UPDATE data_inventory_records SET origin_command_id='first',ownership_json=?1 WHERE record_kind='projection' AND record_id=?2",
        params![serde_json::to_string(&InventoryOwnership::project(P)).unwrap(), target],
    ).unwrap();
    assert_eq!(before, s.load_projection(target).unwrap());
    assert_eq!(original, s.load_command_evidence("head", "first").unwrap());
    assert!(s.project_deletion_inventory(P).is_err());
    let mut scan = s.begin_deletion_inventory(P).unwrap();
    assert!(scan.next_page(128).is_err());
}
#[test]
fn primary_projection_cannot_be_relabelled_from_an_older_valid_origin() {
    stale_projection_origin_is_rejected("head");
}
#[test]
fn companion_projection_cannot_be_relabelled_from_an_older_valid_origin() {
    stale_projection_origin_is_rejected("companion");
}
#[test]
fn derived_projection_bindings_match_actual_rows_and_are_immutable_request_inputs() {
    let (_d, s) = fixture();
    save(&s, "head", "first", P);
    let c = s.lock().unwrap();
    let raw: String = c
        .query_row(
            "SELECT projection_bindings_json FROM data_inventory_commits WHERE command_id='first'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let mut bindings: BTreeMap<String, String> = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        bindings.get("head"),
        record_hash(
            &c,
            InventoryRecordKind::Projection,
            "head",
            &mut ReadBudget::new()
        )
        .unwrap()
        .as_ref()
    );
    bindings.insert("head".into(), "0".repeat(64));
    c.execute(
        "UPDATE data_inventory_commits SET projection_bindings_json=?1 WHERE command_id='first'",
        [serde_json::to_string(&bindings).unwrap()],
    )
    .unwrap();
    drop(c);
    assert!(s.project_deletion_inventory(P).is_err());
    assert!(s
        .begin_deletion_inventory(P)
        .unwrap()
        .next_page(128)
        .is_err());
}
#[test]
fn oversized_raw_row_is_rejected_before_copy_and_no_preview_is_truncated() {
    let (_d, s) = fixture();
    save(&s, "head", "one", P);
    s.lock()
        .unwrap()
        .execute(
            "UPDATE projections SET value_json=?1",
            [format!("\"{}\"", "x".repeat(READ_BYTES + 1))],
        )
        .unwrap();
    assert!(s.project_deletion_inventory(P).is_err());
}
#[test]
fn external_and_managed_resources_are_visible_without_claiming_physical_cleanup() {
    let (_d, s) = fixture();
    let mut i = CommitInventory::project(P, 0);
    i.primary.resources = vec![
        InventoryResource {
            kind: InventoryResourceKind::OriginalRepository,
            identity: "root-fingerprint".into(),
            bytes: None,
        },
        InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity: "retained-operation".into(),
            bytes: None,
        },
        InventoryResource {
            kind: InventoryResourceKind::ProviderOwnedStore,
            identity: "provider-store-fingerprint".into(),
            bytes: None,
        },
    ];
    s.commit_with_inventory("head", 0, "one", &json!({}), &[], &[], &[], &i)
        .unwrap();
    let p = s.project_deletion_inventory(P).unwrap();
    assert_eq!(p.resources.len(), 3);
    assert!(p.resources.iter().all(|r| !r.physical_state_verified));
    assert!(!p.confirmation_available);
}

fn traverse(s: &Store, p: &str, limit: usize) -> Vec<InventoryPage> {
    let mut scan = s.begin_deletion_inventory(p).unwrap();
    let mut result = Vec::new();
    loop {
        let page = scan.next_page(limit).unwrap();
        let complete = page.complete;
        result.push(page);
        if complete {
            break;
        }
    }
    result
}
#[test]
fn paged_inventory_traverses_more_than_ten_thousand_events_without_a_global_cap() {
    let (_d, s) = fixture();
    for batch in 0..11 {
        let events = (0..1000)
            .map(|n| NewEvent::new(Q, "history", json!({"synthetic":batch*1000+n})))
            .collect::<Vec<_>>();
        s.commit(
            &format!("large-{batch}"),
            0,
            &format!("large-command-{batch}"),
            &json!({"projectId":Q}),
            &events,
        )
        .unwrap();
    }
    save(&s, "small-project", "small-command", P);
    let pages = traverse(&s, P, 128);
    let final_page = pages.last().unwrap();
    assert!(final_page.complete);
    assert_eq!(final_page.totals.events, 11001);
    assert_eq!(final_page.totals.search_rows, 11001);
    assert_eq!(final_page.totals.outbox_rows, 11001);
    assert!(!final_page.confirmation_available);
    assert!(!final_page.sql_mapping_complete);
    assert!(pages
        .iter()
        .all(|p| p.records.len() <= 128 && p.resources.len() <= 128));
    assert!(pages.iter().flat_map(|p| &p.records).any(
        |r| r.id == "small-project" && r.disposition == InventoryDisposition::ProjectExclusive
    ));
    for pair in pages.windows(2) {
        assert_eq!(pair[0].digest, pair[1].previous_digest);
    }
    for page in pages {
        let mut preimage = page.clone();
        preimage.digest.clear();
        assert_eq!(
            page.digest,
            hex::encode(Sha256::digest(
                serde_json::to_vec(&("CodeSwitchOS/inventory-page/v1", &preimage)).unwrap()
            ))
        );
    }
}
#[test]
fn paged_scan_invalidates_on_same_connection_write_without_retaining_locks() {
    let (_d, s) = fixture();
    save(&s, "a", "one", P);
    let mut scan = s.begin_deletion_inventory(P).unwrap();
    scan.next_page(1).unwrap();
    save(&s, "b", "two", P);
    assert!(scan.next_page(1).is_err());
    assert!(scan.next_page(1).is_err());
}
#[test]
fn large_shared_command_proof_shortens_nonempty_pages_without_losing_events() {
    let (_d, s) = fixture();
    let events = (0..1000)
        .map(|n| NewEvent::new(P, "synthetic", json!({"index":n})))
        .collect::<Vec<_>>();
    let owners = (1..=12)
        .map(|n| format!("00000000-0000-4000-8000-{n:012}"))
        .collect::<Vec<_>>();
    let mut inventory = CommitInventory::project(P, events.len());
    for event in &mut inventory.events {
        event.ownership.projects = owners.clone();
    }
    let proof_bytes = serde_json::to_vec(&inventory).unwrap().len();
    assert!(proof_bytes < METADATA_BYTES && proof_bytes * 128 > READ_BYTES);
    s.commit_with_inventory(
        "large",
        0,
        "large",
        &json!({}),
        &events,
        &[],
        &[],
        &inventory,
    )
    .unwrap();
    let pages = traverse(&s, P, 128);
    let event_pages = pages
        .iter()
        .filter(|p| p.phase == InventoryScanPhase::Events)
        .collect::<Vec<_>>();
    assert!(event_pages
        .iter()
        .any(|p| !p.records.is_empty() && p.records.len() < 128));
    let observed = event_pages
        .iter()
        .flat_map(|p| &p.records)
        .map(|r| r.id.parse::<u64>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(observed, (1..=1000).collect::<Vec<_>>());
    assert_eq!(pages.last().unwrap().totals.events, 1000);
    assert!(pages.last().unwrap().complete && pages.last().unwrap().sql_mapping_complete);
    for pair in pages.windows(2) {
        assert_eq!(pair[0].digest, pair[1].previous_digest);
    }
}
#[test]
fn paged_scan_invalidates_on_second_connection_write() {
    let (d, s) = fixture();
    save(&s, "a", "one", P);
    let other = Store::open(d.path().join("inventory.db"), &[46; 32]).unwrap();
    let mut scan = s.begin_deletion_inventory(P).unwrap();
    scan.next_page(1).unwrap();
    save(&other, "b", "two", Q);
    assert!(scan.next_page(1).is_err());
}
#[test]
fn paged_scan_invalidates_on_outbox_acknowledgment() {
    let (_d, s) = fixture();
    save(&s, "a", "one", P);
    let proof = s.load_command_evidence("a", "one").unwrap().unwrap();
    let mut scan = s.begin_deletion_inventory(P).unwrap();
    scan.next_page(1).unwrap();
    s.acknowledge_outbox(&proof.events[0].id).unwrap();
    assert!(scan.next_page(1).is_err());
}
#[test]
fn shared_resource_group_spans_pages_and_is_published_only_when_complete() {
    let (_d, s) = fixture();
    let blob = BlobRef {
        hash: "a".repeat(64),
        size: 7,
    };
    for (p, key) in [(P, "a"), (Q, "b")] {
        let mut i = CommitInventory::project(p, 0);
        i.primary.resources = vec![InventoryResource::blob(&blob)];
        i.command.resources = i.primary.resources.clone();
        s.commit_with_inventory(key, 0, key, &json!({}), &[], &[], &[], &i)
            .unwrap();
    }
    let pages = traverse(&s, P, 1);
    let refs = pages
        .iter()
        .filter(|p| p.phase == InventoryScanPhase::References)
        .collect::<Vec<_>>();
    assert!(refs.len() >= 5);
    assert!(refs.iter().take(4).all(|p| p.resources.is_empty()));
    let resources = pages
        .iter()
        .flat_map(|p| p.resources.iter())
        .collect::<Vec<_>>();
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0].reference_count, 4);
    assert_eq!(resources[0].referenced_by_projects, [P, Q]);
    assert!(resources[0].shared && resources[0].ownership_coverage_complete);
    assert!(resources[0].referenced_projects_complete);
    assert!(!resources[0].physical_state_verified);
}
#[test]
fn arbitrarily_shared_resources_keep_every_reference_without_a_global_owner_limit() {
    let (_d, s) = fixture();
    let blob = BlobRef {
        hash: "b".repeat(64),
        size: 3,
    };
    for n in 1..=70 {
        let project = format!("00000000-0000-4000-8000-{n:012}");
        let key = format!("project-{n:03}");
        let mut inventory = CommitInventory::project(&project, 0);
        inventory.primary.resources = vec![InventoryResource::blob(&blob)];
        s.commit_with_inventory(&key, 0, &key, &json!({}), &[], &[], &[], &inventory)
            .unwrap();
    }
    let pages = traverse(&s, P, 7);
    let references = pages
        .iter()
        .flat_map(|p| &p.resource_references)
        .collect::<Vec<_>>();
    assert_eq!(references.len(), 70);
    assert_eq!(
        references
            .iter()
            .flat_map(|r| &r.ownership.as_ref().unwrap().projects)
            .collect::<BTreeSet<_>>()
            .len(),
        70
    );
    let resources = pages.iter().flat_map(|p| &p.resources).collect::<Vec<_>>();
    assert_eq!(resources.len(), 1);
    let resource = resources[0];
    assert_eq!(resource.reference_count, 70);
    assert_eq!(resource.referenced_by_projects.len(), 64);
    assert!(!resource.referenced_projects_complete);
    assert!(resource.shared && resource.ownership_coverage_complete);
    assert!(pages.last().unwrap().sql_mapping_complete);
    assert!(!pages.last().unwrap().confirmation_available);
}
#[test]
fn paged_scan_bounds_each_request_and_cannot_continue_after_completion() {
    let (_d, s) = fixture();
    assert!(s.begin_deletion_inventory("wrong").is_err());
    let mut scan = s.begin_deletion_inventory(P).unwrap();
    assert!(scan.next_page(0).is_err());
    assert!(scan.next_page(129).is_err());
    loop {
        if scan.next_page(1).unwrap().complete {
            break;
        }
    }
    assert!(scan.next_page(1).is_err());
}

fn capture_bound_resources(count: usize) -> Vec<InventoryResource> {
    (0..count)
        .map(|n| InventoryResource {
            kind: InventoryResourceKind::Blob,
            identity: format!("{n:064x}"),
            bytes: Some(8 * 1024 * 1024),
        })
        .collect()
}
#[test]
fn capture_resource_bound_is_complete_in_nonpaged_and_paged_inventory() {
    let (_d, s) = fixture();
    assert_eq!(RECORD_RESOURCE_LIMIT, 516);
    let mut i = CommitInventory::project(P, 0);
    i.primary.resources = capture_bound_resources(RECORD_RESOURCE_LIMIT - 1);
    i.primary.resources.push(InventoryResource {
        kind: InventoryResourceKind::OriginalRepository,
        identity: "excluded-root".into(),
        bytes: None,
    });
    i.command = i.primary.clone();
    s.commit_with_inventory(
        "capture-bound",
        0,
        "capture-bound",
        &json!({"metadataOnly":true}),
        &[],
        &[],
        &[],
        &i,
    )
    .unwrap();
    let whole = s.project_deletion_inventory(P).unwrap();
    assert_eq!(whole.resources.len(), 516);
    assert!(whole
        .resources
        .iter()
        .all(|r| r.reference_count == 2 && !r.physical_state_verified));
    let pages = traverse(&s, P, 128);
    let resources = pages
        .iter()
        .flat_map(|p| &p.resources)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(resources, whole.resources);
    assert_eq!(pages.last().unwrap().totals.resource_references, 1032);
    assert!(pages.last().unwrap().sql_mapping_complete);
}
#[test]
fn capture_resource_bound_rejects_517_before_commit_and_both_readers_reject_corrupt_overflow() {
    let (_d, s) = fixture();
    let before = s.project_deletion_inventory(P).unwrap();
    assert!(original_records(&before, &[]).is_empty());
    let mut i = CommitInventory::project(P, 0);
    i.primary.resources = capture_bound_resources(RECORD_RESOURCE_LIMIT + 1);
    assert!(matches!(
        s.commit_with_inventory("overflow", 0, "overflow", &json!({}), &[], &[], &[], &i),
        Err(Error::InvalidInput)
    ));
    assert_eq!(s.project_deletion_inventory(P).unwrap(), before);
    i.primary.resources.pop();
    s.commit_with_inventory("bound", 0, "bound", &json!({}), &[], &[], &[], &i)
        .unwrap();
    // Corrupt only one normalized reference table in the encrypted fixture.
    // Readers must not truncate the extra reference and report a valid inventory.
    let extra = capture_bound_resources(RECORD_RESOURCE_LIMIT + 1)
        .pop()
        .unwrap();
    s.lock().unwrap().execute(
        "INSERT INTO data_inventory_references(record_kind,record_id,resource_kind,resource_id,reference_json) VALUES('projection','bound','blob',?1,?2)",
        params![extra.identity,serde_json::to_string(&extra).unwrap()],
    ).unwrap();
    assert!(matches!(
        s.project_deletion_inventory(P),
        Err(Error::IntegrityFailed)
    ));
    let mut scan = s.begin_deletion_inventory(P).unwrap();
    assert!(matches!(scan.next_page(128), Err(Error::IntegrityFailed)));
}
#[test]
fn full_capture_attribution_rolls_back_with_all_companions_before_commit() {
    let (_d, s) = fixture();
    let before = s.project_deletion_inventory(P).unwrap();
    assert!(original_records(&before, &[]).is_empty());
    let mut i = CommitInventory::project(P, 1);
    i.primary.resources = capture_bound_resources(RECORD_RESOURCE_LIMIT - 1);
    i.primary.resources.push(InventoryResource {
        kind: InventoryResourceKind::OriginalRepository,
        identity: "excluded-root".into(),
        bytes: None,
    });
    i.command = i.primary.clone();
    i.events[0] = i.primary.clone();
    let updates = [
        ProjectionUpdate {
            key: "selection".into(),
            expected_revision: 0,
            value: json!({"revision":1}),
        },
        ProjectionUpdate {
            key: "journal".into(),
            expected_revision: 0,
            value: json!({"revision":1}),
        },
    ];
    for u in &updates {
        i.companions.insert(u.key.clone(), i.primary.clone());
    }
    let gate = s.dispatch_guard().unwrap();
    assert!(s
        .commit_observed_with_inventory(
            &gate,
            "capture",
            0,
            "final",
            &json!({}),
            &events(),
            &updates,
            &[],
            Some(&i),
            |point| {
                if point == observation::CommitBoundary::BeforeCommit {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            }
        )
        .is_err());
    drop(gate);
    let view = s.project_deletion_inventory(P).unwrap();
    assert_eq!(view, before);
    assert_eq!(view.inventory_commit_records, 1);
    assert_eq!(view.auxiliary_rows, 0);
}

#[test]
fn one_transaction_proof_cache_keeps_byte_charges_and_individual_event_ranges() {
    let (_d, s) = fixture();
    let first = save(&s, "a", "one", P).first_sequence.unwrap().to_string();
    let second = save(&s, "b", "two", Q).first_sequence.unwrap().to_string();
    let mut c = s.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut budget = ReadBudget::new();
    let a = authenticated_attribution(&tx, InventoryRecordKind::Event, &first, "one", &mut budget)
        .unwrap();
    let once = budget.bytes;
    assert_eq!(budget.proof_authentications, 1);
    assert_eq!(a.ownership, InventoryOwnership::project(P));
    assert_eq!(
        authenticated_attribution(&tx, InventoryRecordKind::Event, &first, "one", &mut budget)
            .unwrap(),
        a
    );
    assert_eq!(budget.bytes, once * 2);
    assert_eq!(budget.proof_authentications, 1);
    let other =
        authenticated_attribution(&tx, InventoryRecordKind::Event, &second, "two", &mut budget)
            .unwrap();
    assert_eq!(other.ownership, InventoryOwnership::project(Q));
    assert_eq!(budget.proof_authentications, 2);
    // Returning to the first origin reauthenticates it; only one proof is kept.
    authenticated_attribution(&tx, InventoryRecordKind::Event, &first, "one", &mut budget).unwrap();
    assert_eq!(budget.proof_authentications, 3);
    assert!(authenticated_attribution(
        &tx,
        InventoryRecordKind::Event,
        &second,
        "one",
        &mut budget
    )
    .is_err());
}

#[test]
fn proof_cache_is_not_reused_across_transactions_or_inventory_pages() {
    let (_d, s) = fixture();
    save(&s, "head", "one", P);
    let mut scan = s.begin_deletion_inventory(P).unwrap();
    // Reach the exact original projection so the prior page actually cached
    // its proof; generated application records may sort before it.
    let mut reached_original = false;
    for _ in 0..32 {
        let page = scan.next_page(1).unwrap();
        if page
            .records
            .iter()
            .any(|r| r.kind == InventoryRecordKind::Projection && r.id == "head")
        {
            reached_original = true;
            break;
        }
        assert!(!page.complete);
    }
    assert!(reached_original);
    {
        let mut c = s.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        let mut budget = ReadBudget::new();
        authenticated_attribution(&tx, InventoryRecordKind::Command, "one", "one", &mut budget)
            .unwrap();
        assert_eq!(budget.proof_authentications, 1);
        tx.commit().unwrap();
    }
    // Proof bytes changed without updating the command's authenticated hash.
    let c = s.lock().unwrap();
    c.execute(
        "UPDATE data_inventory_commits SET inventory_json=?1 WHERE command_id='one'",
        [serde_json::to_string(&CommitInventory::project(Q, 1)).unwrap()],
    )
    .unwrap();
    drop(c);
    let rejects = |scan: &mut InventoryScan<'_>| {
        for _ in 0..64 {
            match scan.next_page(1) {
                Err(_) => return true,
                Ok(page) if page.complete => return false,
                Ok(_) => {}
            }
        }
        panic!("bounded fixture scan failed to reach the corrupted original");
    };
    assert!(rejects(&mut scan));
    assert!(rejects(&mut s.begin_deletion_inventory(P).unwrap()));
    let mut c = s.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    assert!(authenticated_attribution(
        &tx,
        InventoryRecordKind::Command,
        "one",
        "one",
        &mut ReadBudget::new()
    )
    .is_err());
}

#[test]
fn cached_proof_still_checks_each_projection_binding() {
    let (_d, s) = fixture();
    save(&s, "head", "one", P);
    let c = s.lock().unwrap();
    c.execute(
        "UPDATE projections SET value_json='{}' WHERE projection_key='head'",
        [],
    )
    .unwrap();
    drop(c);
    let mut c = s.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut budget = ReadBudget::new();
    // A valid command proof cannot authenticate a modified current projection.
    authenticated_attribution(&tx, InventoryRecordKind::Command, "one", "one", &mut budget)
        .unwrap();
    assert!(authenticated_attribution(
        &tx,
        InventoryRecordKind::Projection,
        "head",
        "one",
        &mut budget
    )
    .is_err());
    assert_eq!(budget.proof_authentications, 1);
}

#[test]
fn cached_proof_never_bypasses_page_byte_or_deadline_limits() {
    let (_d, s) = fixture();
    save(&s, "head", "one", P);
    let mut c = s.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut expired = ReadBudget::new();
    authenticated_attribution(
        &tx,
        InventoryRecordKind::Command,
        "one",
        "one",
        &mut expired,
    )
    .unwrap();
    expired.deadline = Instant::now();
    assert!(authenticated_attribution(
        &tx,
        InventoryRecordKind::Command,
        "one",
        "one",
        &mut expired
    )
    .is_err());
    assert_eq!(expired.proof_authentications, 1);
    let mut full = ReadBudget::new();
    authenticated_attribution(&tx, InventoryRecordKind::Command, "one", "one", &mut full).unwrap();
    full.bytes = READ_BYTES;
    assert!(
        authenticated_attribution(&tx, InventoryRecordKind::Command, "one", "one", &mut full)
            .is_err()
    );
    assert!(full.byte_limit_reached);
    assert_eq!(full.proof_authentications, 1);
}

#[test]
fn exact_projection_owner_metadata_authenticates_current_bytes_and_rejects_unknown_rows() {
    let (_d, s) = fixture();
    assert!(s
        .projection_revision_with_ownership("absent")
        .unwrap()
        .is_none());
    save(&s, "head", "one", P);
    assert_eq!(
        s.projection_revision_with_ownership("head").unwrap(),
        Some((1, InventoryOwnership::project(P)))
    );
    s.commit(
        "head",
        1,
        "unclassified-overwrite",
        &json!({"text":"unknown owner"}),
        &[],
    )
    .unwrap();
    assert!(s.projection_revision_with_ownership("head").is_err());
    s.commit_with_inventory(
        "head",
        2,
        "known-owner",
        &json!({"text":"known owner"}),
        &[],
        &[],
        &[],
        &CommitInventory::project(P, 0),
    )
    .unwrap();
    assert_eq!(
        s.projection_revision_with_ownership("head")
            .unwrap()
            .unwrap()
            .0,
        3
    );
    // Corrupt only this private synthetic database. The normal JSON CHECK
    // otherwise refuses fixture setup before the metadata reader is exercised.
    {
        let c = s.lock().unwrap();
        c.pragma_update(None, "ignore_check_constraints", true)
            .unwrap();
        c.execute(
            "UPDATE projections SET value_json='not JSON' WHERE projection_key='head'",
            [],
        )
        .unwrap();
        c.pragma_update(None, "ignore_check_constraints", false)
            .unwrap();
    }
    assert!(s.projection_revision_with_ownership("head").is_err());
    // Revision metadata remains available without trying to parse corrupt bytes.
    assert_eq!(s.projection_revision("head").unwrap(), Some(3));
}

#[test]
fn exact_projection_owner_metadata_rejects_forged_hash_origin_and_ownership() {
    for variant in 0..4 {
        let (_d, s) = fixture();
        save(&s, "head", "one", P);
        save(&s, "other", "other", Q);
        assert!(s
            .projection_revision_with_ownership("head")
            .unwrap()
            .is_some());
        let c = s.lock().unwrap();
        match variant {
            0 => {
                c.execute("UPDATE data_inventory_records SET content_hash=?1 WHERE record_kind='projection' AND record_id='head'", ["0".repeat(64)]).unwrap();
            }
            1 => {
                c.execute("UPDATE data_inventory_records SET origin_command_id='other' WHERE record_kind='projection' AND record_id='head'", []).unwrap();
            }
            2 => {
                c.execute("UPDATE data_inventory_records SET ownership_json=?1 WHERE record_kind='projection' AND record_id='head'", [serde_json::to_string(&InventoryOwnership::project(Q)).unwrap()]).unwrap();
            }
            _ => {
                c.execute(
                    "UPDATE data_inventory_commits SET inventory_json=?1 WHERE command_id='one'",
                    [serde_json::to_string(&CommitInventory::project(Q, 1)).unwrap()],
                )
                .unwrap();
            }
        }
        drop(c);
        assert!(
            s.projection_revision_with_ownership("head").is_err(),
            "accepted forged metadata variant {variant}"
        );
    }
}

#[test]
fn exact_event_owner_rejects_unknown_and_forged_source_attribution() {
    for variant in 0..6 {
        let (_d, s) = fixture();
        assert!(s.event_ownership(1).unwrap().is_none());
        assert!(s.event_ownership(0).is_err());
        let saved = save(&s, "head", "one", P);
        let sequence = saved.first_sequence.unwrap();
        save(&s, "other", "other", Q);
        assert_eq!(
            s.event_ownership(sequence).unwrap(),
            Some(InventoryOwnership::project(P))
        );
        let c = s.lock().unwrap();
        let id = sequence.to_string();
        match variant {
            0 => {
                c.execute(
                    "DELETE FROM data_inventory_records WHERE record_kind='event' AND record_id=?1",
                    [&id],
                )
                .unwrap();
            }
            1 => {
                c.execute("UPDATE data_inventory_records SET content_hash=?1 WHERE record_kind='event' AND record_id=?2", params!["0".repeat(64), id]).unwrap();
            }
            2 => {
                c.execute("UPDATE data_inventory_records SET origin_command_id='other' WHERE record_kind='event' AND record_id=?1", [&id]).unwrap();
            }
            3 => {
                c.execute("UPDATE data_inventory_records SET ownership_json=?1 WHERE record_kind='event' AND record_id=?2", params![serde_json::to_string(&InventoryOwnership::project(Q)).unwrap(), id]).unwrap();
            }
            4 => {
                c.execute(
                    "UPDATE data_inventory_commits SET inventory_json=?1 WHERE command_id='one'",
                    [serde_json::to_string(&CommitInventory::project(Q, 1)).unwrap()],
                )
                .unwrap();
            }
            _ => {
                c.execute(
                    "UPDATE events SET payload_json='{}' WHERE sequence=?1",
                    [sequence],
                )
                .unwrap();
            }
        }
        drop(c);
        assert!(
            s.event_ownership(sequence).is_err(),
            "accepted event metadata corruption {variant}"
        );
    }
}

#[test]
fn authenticated_command_projection_retains_original_revision_and_scope() {
    let (_d, s) = fixture();
    assert!(s
        .authenticated_command_projection("head", "absent")
        .unwrap()
        .is_none());
    assert!(s.authenticated_command_projection("", "one").is_err());
    save(&s, "head", "one", P);
    s.commit_with_inventory(
        "head",
        1,
        "two",
        &json!({"new":true}),
        &[],
        &[],
        &[],
        &CommitInventory::project(P, 0),
    )
    .unwrap();
    let original = s
        .authenticated_command_projection("head", "one")
        .unwrap()
        .unwrap();
    assert_eq!(original.result.revision, 1);
    assert_eq!(original.projection, json!({"synthetic":true}));
    assert_eq!(original.ownership, InventoryOwnership::project(P));
    assert_eq!(
        s.authenticated_command_projection("head", "two")
            .unwrap()
            .unwrap()
            .result
            .revision,
        2
    );
    assert!(matches!(
        s.authenticated_command_projection("other", "one"),
        Err(Error::IdempotencyConflict)
    ));
    // Older generic command receipts remain readable through their existing API,
    // but cannot acquire ownership/causal proof merely by being well formed.
    s.commit("legacy", 0, "old", &json!({"old":true}), &[])
        .unwrap();
    assert!(s.load_command_evidence("legacy", "old").unwrap().is_some());
    assert!(s.authenticated_command_projection("legacy", "old").is_err());
}

#[test]
fn authenticated_command_projection_rejects_forged_bytes_revision_and_attribution() {
    for variant in 0..9 {
        let (_d, s) = fixture();
        save(&s, "head", "one", P);
        save(&s, "other", "other", Q);
        let c = s.lock().unwrap();
        match variant {
            0 => {
                c.execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='one'", []).unwrap();
            }
            1 => {
                c.execute("UPDATE data_inventory_records SET content_hash=?1 WHERE record_kind='command' AND record_id='one'", ["0".repeat(64)]).unwrap();
            }
            2 => {
                c.execute("UPDATE data_inventory_records SET origin_command_id='other' WHERE record_kind='command' AND record_id='one'", []).unwrap();
            }
            3 => {
                c.execute("UPDATE data_inventory_records SET ownership_json=?1 WHERE record_kind='command' AND record_id='one'", [serde_json::to_string(&InventoryOwnership::project(Q)).unwrap()]).unwrap();
            }
            4 => {
                c.execute(
                    "UPDATE data_inventory_commits SET inventory_json=?1 WHERE command_id='one'",
                    [serde_json::to_string(&CommitInventory::project(Q, 1)).unwrap()],
                )
                .unwrap();
            }
            5 => {
                c.execute(
                    "UPDATE commands SET projection_json='{}' WHERE command_id='one'",
                    [],
                )
                .unwrap();
            }
            6 => {
                c.execute("UPDATE commands SET result_json=json_set(result_json,'$.revision',77) WHERE command_id='one'", []).unwrap();
            }
            7 => {
                c.execute(
                    "UPDATE commands SET projection_key='other' WHERE command_id='one'",
                    [],
                )
                .unwrap();
            }
            _ => {
                c.execute(
                    "UPDATE commands SET recorded_at='changed' WHERE command_id='one'",
                    [],
                )
                .unwrap();
            }
        }
        drop(c);
        assert!(
            s.authenticated_command_projection("head", "one").is_err(),
            "accepted command corruption {variant}"
        );
    }
}

#[test]
fn authenticated_command_projection_refuses_oversized_metadata_without_changing_receipts() {
    let (_d, s) = fixture();
    let value = json!({"text":"x".repeat(METADATA_BYTES)});
    s.commit_with_inventory(
        "head",
        0,
        "one",
        &value,
        &[],
        &[],
        &[],
        &CommitInventory::project(P, 0),
    )
    .unwrap();
    assert!(s.authenticated_command_projection("head", "one").is_err());
    assert_eq!(
        s.load_command_evidence("head", "one")
            .unwrap()
            .unwrap()
            .projection,
        value
    );
}
