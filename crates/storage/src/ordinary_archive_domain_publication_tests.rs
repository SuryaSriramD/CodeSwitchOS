use super::super::tests::{Fixture, KEY};
use super::*;
use serde_json::json;

// Explicit private fixture only. This records a synthetic accounting witness
// and changes a marker on an already-open store; it is NOT a complete-coverage
// issuer, a supported format4 activation, or a production native DTO validator.
fn fixture() -> Fixture {
    let f = Fixture::new();
    let app = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    f.store
        .commit_with_inventory(
            ACCOUNTING_KEY,
            0,
            ACCOUNTING_KEY,
            &json!({"fixtureOnly":true}),
            &[],
            &[],
            &[],
            &CommitInventory {
                primary: app.clone(),
                command: app,
                companions: BTreeMap::new(),
                events: vec![],
            },
        )
        .unwrap();
    f.corrupt("UPDATE storage_format_versions SET version=4 WHERE format='direct_chat_journal'");
    f
}
fn scope(f: &Fixture, target: ArchiveRequestDomain) -> ArchiveDomainOriginScope {
    let _gate = f.store.dispatch_guard().unwrap();
    let c = f.store.lock().unwrap();
    let mut scope = ArchiveDomainOriginScope {
        instance: f.store.archive_instance,
        original: f.original.clone(),
        target,
        epoch: activation(&c).unwrap().epoch,
        activation: inventory::authenticated_latest_projection_in(&c, ACTIVATION_KEY)
            .unwrap()
            .unwrap(),
        accounting: fixed_current(
            &c,
            ACCOUNTING_KEY,
            &InventoryOwnership {
                application: true,
                projects: vec![],
            },
        )
        .unwrap()
        .unwrap(),
        lifecycle: ProjectionGuard {
            key: format!("project.lifecycle.v1.{}", f.original.identity.project_id),
            expected_revision: 0,
        },
        seal: vec![],
    };
    scope.seal = scope.mac(&KEY).unwrap().finalize().into_bytes().to_vec();
    scope
}
fn prepare(f: &Fixture, target: ArchiveRequestDomain) -> ArchiveDomainCreateIntent {
    let scope = scope(f, target);
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .prepare_archive_request_domain(
            &gate,
            &f.blobs,
            scope,
            br#"{"fixture":"exact native body"}"#,
        )
        .unwrap()
}
fn publish(f: &Fixture, intent: &ArchiveDomainCreateIntent) -> Result<ArchivePublicationReceipt> {
    let gate = f.store.dispatch_guard()?;
    f.store
        .publish_archive_request_domain(&gate, &f.blobs, intent)
}
fn changes(
    intent: &ArchiveDomainCreateIntent,
    revision: u64,
    body: BlobRef,
) -> Vec<ArchiveRecordChange> {
    let mut record: ArchiveDomainRecord =
        serde_json::from_value(intent.batch.binding.records[0].projection.clone()).unwrap();
    record.body = body;
    vec![ArchiveRecordChange::Domain {
        expected_revision: revision,
        record,
    }]
}
fn normal_update(
    f: &Fixture,
    publication: Uuid,
    changes: &[ArchiveRecordChange],
) -> Result<ArchivePublicationReceipt> {
    let gate = f.store.dispatch_guard()?;
    f.store.publish_archive_update(
        &gate,
        &f.blobs,
        publication,
        f.original.identity.request_id,
        f.original.identity.project_id,
        changes,
        &[],
    )
}

#[test]
fn first_publication_is_atomic_without_another_request_claim() {
    for target in [
        ArchiveRequestDomain::SourceSettlement,
        ArchiveRequestDomain::ParallelProposal {
            native_request_id: "opaque:part/Case Unchanged".into(),
        },
    ] {
        let f = fixture();
        let before = f.counts();
        let command_ids = || {
            let c = f.store.lock().unwrap();
            let ids = c
                .prepare("SELECT command_id FROM commands")
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<std::result::Result<BTreeSet<_>, _>>()
                .unwrap();
            ids
        };
        let before_commands = command_ids();
        let intent = prepare(&f, target.clone());
        assert_eq!(f.counts(), before);
        assert_eq!(intent.original_identity(), &f.original.identity);
        assert_eq!(
            intent.retained_body_bytes(),
            br#"{"fixture":"exact native body"}"#.len()
        );
        let receipt = publish(&f, &intent).unwrap();
        assert!(!receipt.receipt.duplicate);
        let after = f.counts();
        let originals = BTreeSet::from([
            publication_key(intent.publication_id()),
            format!("ordinary-record:{}:0", intent.publication_id()),
            intent.origin.writes[0].key.clone(),
            intent.origin.writes[1].key.clone(),
        ]);
        assert_eq!(originals.len(), 4);
        let mut expected = originals.clone();
        for command in &originals {
            let hash = hex::encode(Sha256::digest(command.as_bytes()));
            expected.insert(format!("execution-continuity:receipt:v1:{hash}"));
            expected.insert(format!("execution-continuity:footprint:v1:{hash}"));
        }
        let observed = command_ids()
            .difference(&before_commands)
            .cloned()
            .collect::<BTreeSet<_>>();
        assert_eq!(observed, expected);
        assert_eq!(after.0, before.0 + expected.len() as u64);
        assert_eq!(after.1, before.1 + 1);
        assert_eq!(after.2, before.2);
        let c = f.store.lock().unwrap();
        let DomainOriginRead::Present { origin, source } =
            read_in(&c, &KEY, &f.original.identity, &target).unwrap()
        else {
            panic!("complete original")
        };
        assert_eq!(origin.first_publication, intent.publication_id());
        assert_eq!(origin.domain_id, intent.domain_id());
        assert_eq!(
            source["originalKey"],
            target.source(&f.original.identity).unwrap().2
        );
    }
}

#[test]
fn faults_roll_back_every_receipt_and_retry_the_same_prepared_intent() {
    use observation::CommitBoundary::*;
    for (boundary, nth) in [
        (TransactionOpened, 1),
        (EventStaged, 1),
        (ProjectionStaged, 1),
        (ProjectionStaged, 2),
        (ProjectionStaged, 3),
        (ProjectionStaged, 4),
        (BeforeCommit, 1),
    ] {
        let f = fixture();
        let intent = prepare(&f, ArchiveRequestDomain::SourceSettlement);
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        let mut seen = 0;
        assert!(f
            .store
            .publish_archive_request_domain_observed(&gate, &f.blobs, &intent, |point| {
                if point == boundary {
                    seen += 1;
                    if seen == nth {
                        return Err(Error::IntegrityFailed);
                    }
                }
                Ok(())
            })
            .is_err());
        drop(gate);
        assert_eq!(f.counts(), before);
        assert!(intent.recover(&f.store.lock().unwrap()).unwrap().is_none());
        assert!(!publish(&f, &intent).unwrap().receipt.duplicate);
    }
}

#[test]
fn lost_ack_and_private_cleanup_recover_only_original_parent_and_origin() {
    let f = fixture();
    let intent = prepare(
        &f,
        ArchiveRequestDomain::ParallelProposal {
            native_request_id: "opaque:suffix".into(),
        },
    );
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .publish_archive_request_domain_observed(&gate, &f.blobs, &intent, |point| {
            if point == observation::CommitBoundary::Committed {
                Err(Error::IntegrityFailed)
            } else {
                Ok(())
            }
        })
        .is_err());
    drop(gate);
    // Remove all private source/domain receipts, leaving protected original
    // origin + parent. Intent recovery does not stage or read those bodies.
    for name in [
        intent.origin.origin.source_key(),
        intent.origin.origin.domain_key(),
    ] {
        f.corrupt(&format!("DELETE FROM data_inventory_records WHERE origin_command_id IN (SELECT command_id FROM commands WHERE projection_key='{name}'); DELETE FROM data_inventory_commits WHERE command_id IN (SELECT command_id FROM commands WHERE projection_key='{name}'); DELETE FROM projections WHERE projection_key='{name}'; DELETE FROM commands WHERE projection_key='{name}';"));
    }
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    let receipt = f
        .store
        .publish_archive_request_domain_observed(&gate, &f.blobs, &intent, |_| {
            panic!("retry reached staging")
        })
        .unwrap();
    assert!(receipt.receipt.duplicate);
    assert_eq!(receipt.publication_id, intent.publication_id());
    assert_eq!(f.counts(), before);
}

#[test]
fn either_missing_protected_original_refuses_recovery_or_second_publication() {
    for remove_origin in [true, false] {
        let f = fixture();
        let intent = prepare(&f, ArchiveRequestDomain::SourceSettlement);
        publish(&f, &intent).unwrap();
        let name = if remove_origin {
            intent.origin.origin.key()
        } else {
            publication_key(intent.publication_id())
        };
        f.corrupt(&format!("DELETE FROM projections WHERE projection_key='{name}'; DELETE FROM commands WHERE command_id='{name}'; DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='{name}';"));
        let before = f.counts();
        assert!(publish(&f, &intent).is_err());
        assert_eq!(f.counts(), before);
    }
}

#[test]
fn prepared_scope_requires_format_four_without_upgrading_legacy_markers() {
    for version in [2, 3] {
        let f = fixture();
        let scope = scope(&f, ArchiveRequestDomain::SourceSettlement);
        f.corrupt(&format!("UPDATE storage_format_versions SET version={version} WHERE format='direct_chat_journal'"));
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .prepare_archive_request_domain(&gate, &f.blobs, scope, br#"{}"#)
            .is_err());
        assert_eq!(f.counts(), before);
        let actual: i64 = f
            .store
            .lock()
            .unwrap()
            .query_row(
                "SELECT version FROM storage_format_versions WHERE format='direct_chat_journal'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(actual, version);
    }
}

#[test]
fn scope_intent_and_dispatch_are_bound_to_exact_store_and_body() {
    let f = fixture();
    let other = fixture();
    let scope = scope(&f, ArchiveRequestDomain::SourceSettlement);
    let other_gate = other.store.dispatch_guard().unwrap();
    assert!(other
        .store
        .prepare_archive_request_domain(&other_gate, &other.blobs, scope, br#"{}"#)
        .is_err());
    let mut intent = prepare(&f, ArchiveRequestDomain::SourceSettlement);
    assert!(f
        .store
        .publish_archive_request_domain(&other_gate, &f.blobs, &intent)
        .is_err());
    let before = f.counts();
    intent.body[0] = b' ';
    assert!(publish(&f, &intent).is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn changed_accounting_activation_or_lifecycle_refuses_first_effect() {
    for changed in [ACCOUNTING_KEY, ACTIVATION_KEY, "lifecycle"] {
        let f = fixture();
        let intent = prepare(&f, ArchiveRequestDomain::SourceSettlement);
        if changed == "lifecycle" {
            let key = &intent.scope.lifecycle.key;
            f.store.commit_with_inventory(key, 0, "fixture-deleting", &json!({"projectId": f.original.identity.project_id, "generation":1,"state":"deleting"}), &[], &[], &[], &CommitInventory::project(&f.original.identity.project_id.to_string(),0)).unwrap();
        } else {
            // Even a same-byte value at a new revision is not the exact capture.
            let value = f.store.load_projection(changed).unwrap().unwrap().value;
            let app = InventoryAttribution {
                ownership: InventoryOwnership {
                    application: true,
                    projects: vec![],
                },
                resources: vec![],
            };
            f.store
                .commit_with_inventory(
                    changed,
                    1,
                    "fixture-new-authority",
                    &value,
                    &[],
                    &[],
                    &[],
                    &CommitInventory {
                        primary: app.clone(),
                        command: app,
                        companions: BTreeMap::new(),
                        events: vec![],
                    },
                )
                .unwrap();
        }
        let before = f.counts();
        assert!(publish(&f, &intent).is_err());
        assert_eq!(f.counts(), before);
    }
}

#[test]
fn two_prepared_originals_cannot_rebase_the_same_domain() {
    let f = fixture();
    let first = prepare(&f, ArchiveRequestDomain::SourceSettlement);
    let second = prepare(&f, ArchiveRequestDomain::SourceSettlement);
    assert_ne!(first.publication_id(), second.publication_id());
    publish(&f, &first).unwrap();
    let before = f.counts();
    assert!(publish(&f, &second).is_err());
    assert_eq!(f.counts(), before);
    assert!(publish(&f, &first).unwrap().receipt.duplicate);
}

#[test]
fn ordinary_update_cannot_create_format_four_domains_or_reinterpret_origin_receipt() {
    let f = fixture();
    let intent = prepare(&f, ArchiveRequestDomain::SourceSettlement);
    let body = f.blobs.put(br#"{"fixture":"exact native body"}"#).unwrap();
    let change = changes(&intent, 0, body);
    let before = f.counts();
    assert!(normal_update(&f, Uuid::new_v4(), &change).is_err());
    assert_eq!(f.counts(), before);
    assert!(validate_fresh_format_in(&f.store.lock().unwrap(), &change).is_err());
    publish(&f, &intent).unwrap();
    let before = f.counts();
    assert!(normal_update(&f, intent.publication_id(), &change).is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn existing_format_four_update_requires_origin_and_preserves_exact_source() {
    let f = fixture();
    let target = ArchiveRequestDomain::ParallelProposal {
        native_request_id: "opaque:part:Unchanged".into(),
    };
    let intent = prepare(&f, target.clone());
    publish(&f, &intent).unwrap();
    let before_source = fixed_original(
        &f.store.lock().unwrap(),
        &intent.origin.origin.source_key(),
        &InventoryOwnership::project(f.original.identity.project_id.to_string()),
    )
    .unwrap()
    .unwrap()
    .projection;
    let change = changes(&intent, 1, f.blobs.put(br#"{"changed":true}"#).unwrap());
    let publication = Uuid::new_v4();
    assert!(
        !normal_update(&f, publication, &change)
            .unwrap()
            .receipt
            .duplicate
    );
    let before = f.counts();
    assert!(
        normal_update(&f, publication, &change)
            .unwrap()
            .receipt
            .duplicate
    );
    assert_eq!(f.counts(), before);
    let c = f.store.lock().unwrap();
    let DomainOriginRead::Present { source, .. } =
        read_in(&c, &KEY, &f.original.identity, &target).unwrap()
    else {
        panic!("existing origin")
    };
    assert_eq!(source, before_source);
    drop(c);
    let origin = intent.origin.origin.key();
    f.corrupt(&format!("DELETE FROM projections WHERE projection_key='{origin}'; DELETE FROM commands WHERE command_id='{origin}';"));
    let next = changes(&intent, 2, f.blobs.put(br#"{"changed":2}"#).unwrap());
    let before = f.counts();
    assert!(normal_update(&f, Uuid::new_v4(), &next).is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn format_three_generic_update_behavior_is_not_silently_activated() {
    let f = fixture();
    let intent = prepare(&f, ArchiveRequestDomain::SourceSettlement);
    f.corrupt("UPDATE storage_format_versions SET version=3 WHERE format='direct_chat_journal'");
    let change = changes(&intent, 0, f.blobs.put(br#"{}"#).unwrap());
    assert!(
        !normal_update(&f, Uuid::new_v4(), &change)
            .unwrap()
            .receipt
            .duplicate
    );
    assert!(matches!(
        read_in(
            &f.store.lock().unwrap(),
            &KEY,
            &f.original.identity,
            &ArchiveRequestDomain::SourceSettlement
        )
        .unwrap(),
        DomainOriginRead::RecoveryRequired { origin: None }
    ));
}
