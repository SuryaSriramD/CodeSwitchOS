use super::*;
use serde_json::json;
const APP_KEY: [u8; 32] = [199; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    blobs: BlobStore,
    project: Uuid,
    conversation: Uuid,
    turn: Uuid,
    request: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("body.db"), &APP_KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &APP_KEY).unwrap();
        let f = Self {
            dir,
            store,
            blobs,
            project: Uuid::new_v4(),
            conversation: Uuid::new_v4(),
            turn: Uuid::new_v4(),
            request: Uuid::new_v4(),
        };
        f.store.commit(SourceNamespace::Journal.key(),0,"body-source-1",&json!({"conversations":[{"id":f.conversation,"projectId":f.project,"title":"private original title","updatedAt":2,"turns":[{"id":f.turn,"commandId":f.request,"phase":"interrupted","prompt":"private original prompt"}]}]}),&[]).unwrap();
        let gate = f.store.dispatch_guard().unwrap();
        f.store
            .begin_archive_migration(&gate, &"a".repeat(64), 0)
            .unwrap();
        while !f
            .store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
        {
            f.store.step_archive_migration_identities(&gate).unwrap();
        }
        drop(gate);
        f
    }
    fn next(&self) -> ArchiveNextBodyItem {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .prepare_next_archive_body_item(&gate)
            .unwrap()
            .unwrap()
    }
    fn map(&self, handle: &ArchiveNextBodyItem) -> ArchiveMappedBodyItem {
        let item = handle.item();
        match item.kind() {
            ArchiveMigrationItemKind::ConversationHeader {
                project_id,
                conversation_id,
                first_turn,
                last_turn_ordinal,
                closed_through_ordinal,
                title,
                provider,
                updated_at,
                phase,
            } => ArchiveMappedBodyItem::Conversation(Box::new(IndexedConversationRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: *project_id,
                conversation_id: *conversation_id,
                body: self.blobs.put(item.canonical_body().unwrap()).unwrap(),
                catalog: CatalogMetadata {
                    title: title.clone(),
                    provider: *provider,
                    updated_at: *updated_at,
                    phase: *phase,
                    needs_attention: false,
                },
                first_turn: first_turn.clone(),
                last_turn_ordinal: *last_turn_ordinal,
                closed_through_ordinal: *closed_through_ordinal,
                redaction_generation: 1,
            })),
            ArchiveMigrationItemKind::Turn {
                identity,
                ordinal,
                closed,
            } => ArchiveMappedBodyItem::Turn(Box::new(IndexedTurnRecord {
                format: INDEXED_RECORD_FORMAT,
                identity: identity.clone(),
                body: self.blobs.put(item.canonical_body().unwrap()).unwrap(),
                ordinal: *ordinal,
                closed: *closed,
            })),
            ArchiveMigrationItemKind::ActiveTurn { .. } => {
                ArchiveMappedBodyItem::Quarantine(ArchiveBodyQuarantine::OwnerEvidenceRequired)
            }
            _ => panic!("unexpected fixture item"),
        }
    }
    fn publish(
        &self,
        handle: &ArchiveNextBodyItem,
        mapped: &ArchiveMappedBodyItem,
    ) -> Result<ArchiveBodyMigrationReceipt> {
        let gate = self.store.dispatch_guard()?;
        self.store
            .publish_archive_body_item(&gate, &self.blobs, handle, mapped)
    }
    fn copy(&self) -> ArchiveBodyMigrationReceipt {
        let h = self.next();
        let m = self.map(&h);
        self.publish(&h, &m).unwrap()
    }
    fn progress(&self) -> Result<ArchiveBodyMigrationProgress> {
        let gate = self.store.dispatch_guard()?;
        self.store.archive_body_migration_progress(&gate)
    }
}
#[test]
fn historical_bodies_keep_first_request_receipt_and_quarantine_owner_without_activation() {
    let f = Fixture::new();
    let first = request_claims::original_request_projection_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        f.project,
        f.request,
    )
    .unwrap()
    .unwrap();
    f.copy();
    f.copy();
    let end = f.copy();
    assert!(end.progress.source_item_scan_complete);
    assert_eq!(
        (
            end.progress.visited_items,
            end.progress.copied_records,
            end.progress.quarantined_items
        ),
        (3, 2, 1)
    );
    let final_original = request_claims::original_request_projection_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        f.project,
        f.request,
    )
    .unwrap()
    .unwrap();
    assert_eq!(first.projection, final_original.projection);
    assert_eq!(first.result, final_original.result);
    let read = f
        .store
        .read_ordinary_archive_request(&f.blobs, f.project, f.request)
        .unwrap();
    assert!(matches!(
        read,
        ExactRequestRead::Present {
            request: ProtectedRequestRecord {
                publication_digest: None,
                ..
            },
            ..
        }
    ));
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .prepare_next_archive_body_item(&gate)
        .unwrap()
        .is_none());
    assert!(matches!(
        publication::activation(&f.store.lock().unwrap()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    drop(gate);
    let reopened = Store::open(f.dir.path().join("body.db"), &APP_KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert_eq!(
        reopened.archive_body_migration_progress(&gate).unwrap(),
        end.progress
    );
}
#[test]
fn body_publication_is_atomic_at_every_boundary_and_lost_ack_is_historical() {
    use observation::CommitBoundary::*;
    for boundary in [
        TransactionOpened,
        EventStaged,
        EventsStaged,
        ProjectionStaged,
        BeforeCommit,
        Committed,
    ] {
        let f = Fixture::new();
        let h = f.next();
        let m = f.map(&h);
        let before = f.progress().unwrap();
        let gate = f.store.dispatch_guard().unwrap();
        let result = f
            .store
            .publish_archive_body_item_observed(&gate, &f.blobs, &h, &m, |seen| {
                if seen == boundary {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            });
        assert!(result.is_err());
        drop(gate);
        if boundary == Committed {
            assert_eq!(f.progress().unwrap().visited_items, 1);
            assert!(f.publish(&h, &m).unwrap().publication.receipt.duplicate);
        } else {
            assert_eq!(f.progress().unwrap(), before);
            assert!(f
                .store
                .load_projection(&conversation_key(f.project, f.conversation))
                .unwrap()
                .is_none());
            assert!(!f.publish(&h, &m).unwrap().publication.receipt.duplicate);
        }
    }
}
#[test]
fn stale_prepared_body_item_cannot_overwrite_later_cursor_and_changed_retry_conflicts() {
    let f = Fixture::new();
    let first = f.next();
    let stale = f.next();
    let m = f.map(&first);
    f.publish(&first, &m).unwrap();
    assert!(matches!(
        f.publish(&stale, &m),
        Err(Error::GuardConflict { .. })
    ));
    assert!(matches!(
        f.publish(
            &first,
            &ArchiveMappedBodyItem::Quarantine(ArchiveBodyQuarantine::NativeValidationRequired)
        ),
        Err(Error::IdempotencyConflict)
    ));
    assert_eq!(f.progress().unwrap().visited_items, 1);
}
#[test]
fn body_copy_refuses_changed_source_bytes_and_cross_conversation_mapping() {
    let f = Fixture::new();
    let h = f.next();
    let mut m = f.map(&h);
    let ArchiveMappedBodyItem::Conversation(ref mut record) = m else {
        unreachable!()
    };
    record.body = f.blobs.put(br#"{"changed":"not original"}"#).unwrap();
    assert!(matches!(f.publish(&h, &m), Err(Error::IntegrityFailed)));
    let mut m = f.map(&h);
    let ArchiveMappedBodyItem::Conversation(ref mut record) = m else {
        unreachable!()
    };
    record.conversation_id = Uuid::new_v4();
    assert!(matches!(f.publish(&h, &m), Err(Error::InvalidInput)));
    let m = f.map(&h);
    f.store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET request_hash=?1 WHERE command_id='body-source-1'",
            ["b".repeat(64)],
        )
        .unwrap();
    assert!(f.publish(&h, &m).is_err());
    assert!(f
        .store
        .load_projection(&conversation_key(f.project, f.conversation))
        .unwrap()
        .is_none());
}
#[test]
fn missing_body_cursor_or_latest_original_cannot_restart_against_retained_root() {
    for mode in 0..3 {
        let f = Fixture::new();
        f.copy();
        let prior = f.store.load_projection(KEY).unwrap().unwrap();
        f.copy();
        let c = f.store.lock().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        match mode {
            0 => {
                c.execute("DELETE FROM projections WHERE projection_key=?1", [KEY])
                    .unwrap();
            }
            1 => {
                c.execute("DELETE FROM commands WHERE projection_key=?1", [KEY])
                    .unwrap();
                c.execute("DELETE FROM projections WHERE projection_key=?1", [KEY])
                    .unwrap();
            }
            _ => {
                c.execute(
                    "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
                    params![
                        prior.revision,
                        serde_json::to_string(&prior.value).unwrap(),
                        KEY
                    ],
                )
                .unwrap();
            }
        };
        drop(c);
        assert!(f.progress().is_err());
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f.store.prepare_next_archive_body_item(&gate).is_err());
    }
}
#[test]
fn original_child_binding_and_lifecycle_guard_remain_required() {
    let f = Fixture::new();
    f.copy();
    let h = f.next();
    let m = f.map(&h);
    let owner = InventoryAttribution {
        ownership: InventoryOwnership::project(f.project.to_string()),
        resources: vec![],
    };
    f.store
        .commit_with_inventory(
            &format!("project.lifecycle.v1.{}", f.project),
            0,
            "deleting-during-body-copy",
            &json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleting"}),
            &[],
            &[],
            &[],
            &CommitInventory {
                primary: owner.clone(),
                command: owner,
                companions: Default::default(),
                events: vec![],
            },
        )
        .unwrap();
    assert!(f.publish(&h, &m).is_err());
    assert!(f
        .store
        .load_projection(&turn_key(f.project, f.turn))
        .unwrap()
        .is_none());
    let c = f.store.lock().unwrap();
    c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    c.execute(
        "DELETE FROM events WHERE kind='ordinary.archive.publication.v1'",
        [],
    )
    .unwrap();
    assert!(publication::bound_head_in(
        &c,
        &APP_KEY,
        &conversation_key(f.project, f.conversation),
        &InventoryOwnership::project(f.project.to_string())
    )
    .is_err());
}
#[test]
fn protected_body_parent_retains_no_private_text_or_blob_reachability() {
    let f = Fixture::new();
    let receipt = f.copy();
    let c = f.store.lock().unwrap();
    let proof = inventory::authenticated_command_projection_in(
        &c,
        KEY,
        &receipt.publication.publication_id.to_string(),
    )
    .unwrap()
    .unwrap();
    let text = serde_json::to_string(&proof.projection).unwrap();
    assert!(!text.contains("private original"));
    assert!(!text.contains("\"body\""));
    let owner = inventory::retained_attribution_in(
        &c,
        InventoryRecordKind::Command,
        &receipt.publication.publication_id.to_string(),
    )
    .unwrap();
    assert_eq!(owner, application());
    let event_owner = inventory::retained_attribution_in(
        &c,
        InventoryRecordKind::Event,
        &proof.result.first_sequence.unwrap().to_string(),
    )
    .unwrap();
    assert_eq!(
        event_owner.ownership,
        InventoryOwnership::project(f.project.to_string())
    );
    assert!(!event_owner.resources.is_empty());
}

#[test]
fn concurrent_body_owners_publish_one_cursor_revision_without_partial_children() {
    let f = Fixture::new();
    let other = Store::open(f.dir.path().join("body.db"), &APP_KEY).unwrap();
    let first = f.next();
    let second = f.next();
    let first_mapping = f.map(&first);
    let second_mapping = f.map(&second);
    let barrier = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let barrier = &barrier;
        let store = &f.store;
        let blobs = &f.blobs;
        let one = scope.spawn(move || {
            barrier.wait();
            let gate = store.dispatch_guard().unwrap();
            store.publish_archive_body_item(&gate, blobs, &first, &first_mapping)
        });
        let store = &other;
        let two = scope.spawn(move || {
            barrier.wait();
            let gate = store.dispatch_guard().unwrap();
            store.publish_archive_body_item(&gate, blobs, &second, &second_mapping)
        });
        [one.join().unwrap(), two.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|v| v.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|v| matches!(v, Err(Error::GuardConflict { .. })))
            .count(),
        1
    );
    assert_eq!(f.progress().unwrap().visited_items, 1);
    let c = f.store.lock().unwrap();
    let count: u64 = c
        .query_row(
            "SELECT count(*) FROM commands WHERE command_id LIKE 'ordinary-record:%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 2); // Header and its catalog head share the sole parent.
}
#[test]
fn domain_original_locator_is_authenticated_project_content_and_not_global_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("domains.db"), &APP_KEY).unwrap();
    let blobs = BlobStore::open(dir.path().join("blobs"), &APP_KEY).unwrap();
    let project = Uuid::new_v4();
    store.commit(SourceNamespace::Journal.key(),0,"domain-source",&json!({"conversations":[],"failoverPolicies":{project.to_string():{"policy":{"enabled":false},"receipts":{}}}}),&[]).unwrap();
    let gate = store.dispatch_guard().unwrap();
    store
        .begin_archive_migration(&gate, &"c".repeat(64), 0)
        .unwrap();
    store.step_archive_migration_identities(&gate).unwrap();
    let handle = store
        .prepare_next_archive_body_item(&gate)
        .unwrap()
        .unwrap();
    let mapped = ArchiveMappedBodyItem::Domain(Box::new(ArchiveDomainRecord {
        format: INDEXED_RECORD_FORMAT,
        kind: ArchiveDomainKind::FailoverPolicy,
        project_id: project,
        id: project,
        body: blobs.put(handle.item().canonical_body().unwrap()).unwrap(),
        legacy_source: None,
    }));
    let receipt = store
        .publish_archive_body_item(&gate, &blobs, &handle, &mapped)
        .unwrap();
    let key = format!("{NAMESPACE}policy.{project}.{project}");
    let c = store.lock().unwrap();
    let child = publication::bound_head_in(
        &c,
        &APP_KEY,
        &key,
        &InventoryOwnership::project(project.to_string()),
    )
    .unwrap()
    .unwrap();
    let domain: ArchiveDomainRecord = serde_json::from_value(child.projection).unwrap();
    domain.validate().unwrap();
    assert_eq!(
        domain.legacy_source.as_ref().unwrap().original_key,
        project.to_string()
    );
    let parent = original(&c, &APP_KEY, receipt.publication.publication_id)
        .unwrap()
        .unwrap()
        .0;
    assert!(parent.projection.get("originalKey").is_none());
    assert!(parent.projection.get("legacySource").is_none());
    assert!(matches!(
        publication::validate_live_domain_sources(&[ArchiveRecordChange::Domain {
            expected_revision: 1,
            record: domain
        }]),
        Err(Error::InvalidInput)
    ));
}
