use super::*;
use serde_json::json;

const KEY: [u8; 32] = [116; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    blobs: BlobStore,
    spec: RequestClaimSpec,
    request: ProtectedRequestRecord,
    changes: Vec<ArchiveRecordChange>,
}
impl Fixture {
    fn new(activate: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("records.db"), &KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
        let epoch = Uuid::new_v4();
        crate::request_claims::tests::seed_empty_fixture(&store, epoch);
        if activate {
            let owner = InventoryAttribution {
                ownership: InventoryOwnership {
                    application: true,
                    projects: vec![],
                },
                resources: vec![],
            };
            store
                .commit_with_inventory(
                    ACTIVATION_KEY,
                    0,
                    "synthetic-activation",
                    &serde_json::to_value(Activation {
                        migration: None,
                        format: INDEXED_RECORD_FORMAT,
                        epoch,
                        manifest_digest: "a".repeat(64),
                        checkpoint_digest: "b".repeat(64),
                    })
                    .unwrap(),
                    &[],
                    &[],
                    &[],
                    &CommitInventory {
                        primary: owner.clone(),
                        command: owner,
                        companions: BTreeMap::new(),
                        events: vec![],
                    },
                )
                .unwrap();
        }
        let identity = RequestIdentity {
            request_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: hex::encode(Sha256::digest(b"native-frozen-input")),
        };
        let request = ProtectedRequestRecord {
            format: FORMAT,
            identity: identity.clone(),
            provenance: RequestProvenance::Live,
            publication_digest: None,
        };
        let spec = RequestClaimSpec {
            epoch,
            expected_root_revision: 1,
            request_id: identity.request_id,
            project_id: identity.project_id,
            conversation_id: identity.conversation_id,
            turn_id: identity.turn_id,
            descriptor_digest: identity.descriptor_digest.clone(),
            lifecycle_guard: ProjectionGuard {
                key: format!("project.lifecycle.v1.{}", identity.project_id),
                expected_revision: 0,
            },
        };
        let changes = vec![
            ArchiveRecordChange::Conversation {
                expected_revision: 0,
                record: IndexedConversationRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: identity.project_id,
                    conversation_id: identity.conversation_id,
                    body: blobs.put(br#"{"settings":{}}"#).unwrap(),
                    catalog: CatalogMetadata {
                        title: "Private conversation".into(),
                        provider: ArchiveProvider::Codex,
                        updated_at: 1,
                        phase: Some(ArchivePhase::Queued),
                        needs_attention: false,
                    },
                    last_turn_ordinal: 1,
                    first_turn: Some(identity.clone()),
                    closed_through_ordinal: 0,
                    redaction_generation: 1,
                },
            },
            ArchiveRecordChange::Turn {
                expected_revision: 0,
                record: IndexedTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    identity: identity.clone(),
                    body: blobs
                        .put(br#"{"prompt":"original private request","events":[]}"#)
                        .unwrap(),
                    ordinal: 1,
                    closed: false,
                },
            },
            ArchiveRecordChange::ActiveTurn {
                expected_revision: 0,
                record: ActiveTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: identity.project_id,
                    conversation_id: identity.conversation_id,
                    identity: Some(identity),
                },
            },
        ];
        Self {
            dir,
            store,
            blobs,
            spec,
            request,
            changes,
        }
    }
    fn publish(&self) -> Result<RequestClaimCommit> {
        let gate = self.store.dispatch_guard()?;
        self.store.publish_fresh_archive_request(
            &gate,
            &self.blobs,
            &self.spec,
            &self.request,
            &self.changes,
            &[],
        )
    }
    fn read(&self) -> Result<ExactRequestRead> {
        self.store.read_ordinary_archive_request(
            &self.blobs,
            self.spec.project_id,
            self.spec.request_id,
        )
    }
    fn update_turn(&self) -> ArchiveRecordChange {
        let ArchiveRecordChange::Turn { record, .. } = &self.changes[1] else {
            panic!("turn")
        };
        let mut record = record.clone();
        record.body = self
            .blobs
            .put(br#"{"prompt":"original private request","events":["answer"]}"#)
            .unwrap();
        ArchiveRecordChange::Turn {
            expected_revision: 1,
            record,
        }
    }
    fn update(
        &self,
        id: Uuid,
        changes: &[ArchiveRecordChange],
    ) -> Result<ArchivePublicationReceipt> {
        let gate = self.store.dispatch_guard()?;
        self.store.publish_archive_update(
            &gate,
            &self.blobs,
            id,
            self.spec.request_id,
            self.spec.project_id,
            changes,
            &[],
        )
    }
    fn assert_unused(&self) {
        assert!(matches!(
            self.store
                .inspect_request_claim(self.spec.project_id, self.spec.request_id)
                .unwrap(),
            RequestClaimInspection::UnusedAtRoot { .. }
        ));
        for change in &self.changes {
            assert!(self.store.load_projection(&change.key()).unwrap().is_none());
        }
        let c = self.store.lock().unwrap();
        assert_eq!(
            c.query_row("SELECT count(*) FROM ordinary_archive_catalog", [], |r| r
                .get::<_, u64>(
                0
            ))
            .unwrap(),
            0
        );
        assert_eq!(
            c.query_row("SELECT count(*) FROM ordinary_archive_turns", [], |r| r
                .get::<_, u64>(0))
                .unwrap(),
            0
        );
    }
}

#[test]
fn typed_publisher_stays_unavailable_without_activation_and_rejects_historical_seed() {
    let f = Fixture::new(false);
    assert!(matches!(
        f.publish(),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    f.assert_unused();
    let mut f = Fixture::new(true);
    f.request.provenance = RequestProvenance::FrozenJournal {
        manifest_digest: "c".repeat(64),
        source_revision: 1,
        source_digest: "d".repeat(64),
    };
    assert!(matches!(f.publish(), Err(Error::InvalidInput)));
    f.assert_unused();
}

#[test]
fn fresh_parent_children_index_and_protected_binding_commit_atomically() {
    let mut f = Fixture::new(true);
    f.request.publication_digest = Some("f".repeat(64));
    assert!(matches!(
        f.publish().unwrap(),
        RequestClaimCommit::Fresh { .. }
    ));
    let ExactRequestRead::Present { request, body, .. } = f.read().unwrap() else {
        panic!("present")
    };
    assert_ne!(request.publication_digest, f.request.publication_digest);
    assert!(String::from_utf8(body)
        .unwrap()
        .contains("original private request"));
    let c = f.store.lock().unwrap();
    for change in &f.changes {
        let proof = bound_head_in(&c, &KEY, &change.key(), &change.attribution().ownership)
            .unwrap()
            .unwrap();
        assert_eq!(proof.projection, change.value().unwrap());
        assert_eq!(proof.result.revision, 1);
    }
    let head = bound_head_in(
        &c,
        &KEY,
        &index::catalog_key(f.spec.project_id),
        &protected(f.spec.project_id).ownership,
    )
    .unwrap()
    .unwrap();
    assert_eq!(head.projection["generation"], 1);
    assert_eq!(head.projection["conversationCount"], 1);
    assert_eq!(
        c.query_row("SELECT count(*) FROM ordinary_archive_catalog", [], |r| r
            .get::<_, u64>(
            0
        ))
        .unwrap(),
        1
    );
    assert_eq!(
        c.query_row("SELECT count(*) FROM ordinary_archive_turns", [], |r| r
            .get::<_, u64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn all_publication_faults_roll_back_every_record_and_lost_ack_never_returns_fresh() {
    for stop in [
        "opened",
        "event",
        "first-record",
        "child-record",
        "before",
        "committed",
    ] {
        let f = Fixture::new(true);
        let gate = f.store.dispatch_guard().unwrap();
        let mut projections = 0;
        let result = f.store.publish_fresh_archive_observed(
            &gate,
            &f.blobs,
            &f.spec,
            &f.request,
            &f.changes,
            &[],
            |seen| {
                if matches!(seen, observation::CommitBoundary::ProjectionStaged) {
                    projections += 1;
                }
                let fail = matches!(
                    (stop, seen),
                    ("opened", observation::CommitBoundary::TransactionOpened)
                        | ("event", observation::CommitBoundary::EventStaged)
                        | ("before", observation::CommitBoundary::BeforeCommit)
                        | ("committed", observation::CommitBoundary::Committed)
                ) || stop == "first-record" && projections == 1
                    || stop == "child-record" && projections == 3;
                if fail {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.is_err(), "{stop}");
        drop(gate);
        if stop == "committed" {
            assert!(matches!(
                f.publish().unwrap(),
                RequestClaimCommit::Existing { .. }
            ));
            assert!(matches!(
                f.read().unwrap(),
                ExactRequestRead::Present { .. }
            ));
        } else {
            f.assert_unused();
        }
    }
}

#[test]
fn wrong_blob_key_missing_content_and_aggregate_body_overflow_never_claim() {
    let f = Fixture::new(true);
    let wrong = BlobStore::open(f.dir.path().join("other"), &[43; 32]).unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store
            .publish_fresh_archive_request(&gate, &wrong, &f.spec, &f.request, &f.changes, &[]),
        Err(Error::BlobAuthenticationFailed)
    ));
    drop(gate);
    f.assert_unused();
    let f = Fixture::new(true);
    let reference = f.changes[1].body().unwrap();
    fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", reference.hash)),
    )
    .unwrap();
    assert!(f.publish().is_err());
    f.assert_unused();
    let mut f = Fixture::new(true);
    let one = f.blobs.put(&vec![b'x'; 4 * 1024 * 1024]).unwrap();
    let two = f.blobs.put(&vec![b'y'; 4 * 1024 * 1024]).unwrap();
    if let ArchiveRecordChange::Conversation { record, .. } = &mut f.changes[0] {
        record.body = one;
    }
    if let ArchiveRecordChange::Turn { record, .. } = &mut f.changes[1] {
        record.body = two;
    }
    assert!(matches!(f.publish(), Err(Error::InvalidInput)));
    f.assert_unused();
}

#[test]
fn body_only_update_has_original_proof_and_does_not_mutate_catalog_generation() {
    let f = Fixture::new(true);
    f.publish().unwrap();
    let before = f
        .store
        .load_projection(&index::catalog_key(f.spec.project_id))
        .unwrap()
        .unwrap();
    let changes = [f.update_turn()];
    let id = Uuid::new_v4();
    let result = f.update(id, &changes).unwrap();
    assert!(!result.receipt.duplicate);
    assert!(f.update(id, &changes).unwrap().receipt.duplicate);
    let after = f
        .store
        .load_projection(&index::catalog_key(f.spec.project_id))
        .unwrap()
        .unwrap();
    assert_eq!(before, after);
    let ExactRequestRead::Present { body, .. } = f.read().unwrap() else {
        panic!("present")
    };
    assert!(String::from_utf8(body).unwrap().contains("answer"));
    let mut changed = changes[0].clone();
    if let ArchiveRecordChange::Turn { record, .. } = &mut changed {
        record.closed = true;
    }
    assert!(matches!(
        f.update(id, &[changed]),
        Err(Error::IdempotencyConflict)
    ));
}

#[test]
fn damaged_parent_binding_or_missing_child_never_becomes_present_or_unused() {
    for damage in ["parent", "head", "both"] {
        let f = Fixture::new(true);
        f.publish().unwrap();
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        if damage == "parent" {
            c.execute(
                "UPDATE events SET payload_json='{}' WHERE kind=?1",
                [BINDING_EVENT],
            )
            .unwrap();
        } else {
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [f.request.identity.turn_key()],
            )
            .unwrap();
            if damage == "both" {
                c.execute(
                    "DELETE FROM commands WHERE projection_key=?1",
                    [f.request.identity.turn_key()],
                )
                .unwrap();
            }
        }
        drop(c);
        assert!(
            matches!(f.read().unwrap(), ExactRequestRead::RecoveryRequired { .. }),
            "{damage}"
        );
        assert!(matches!(
            f.store
                .inspect_request_claim(f.spec.project_id, f.spec.request_id)
                .unwrap(),
            RequestClaimInspection::Occupied { .. }
        ));
    }
}

#[test]
fn stale_record_or_current_deleting_lifecycle_rolls_back_the_whole_fresh_batch() {
    for lifecycle in [false, true] {
        let mut f = Fixture::new(true);
        if lifecycle {
            f.store.commit_with_inventory(&f.spec.lifecycle_guard.key,0,"deleting",&json!({"schema_version":1,"project_id":f.spec.project_id,"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&f.spec.project_id.to_string(),0)).unwrap();
            f.spec.lifecycle_guard.expected_revision = 1;
        } else if let ArchiveRecordChange::Turn {
            expected_revision, ..
        } = &mut f.changes[1]
        {
            *expected_revision = 1;
        }
        assert!(f.publish().is_err());
        f.assert_unused();
    }
}

#[test]
fn current_schema_is_dormant_and_preserves_schema_six_original_receipts_on_restore() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let store = Store::open(&path, &KEY).unwrap();
    store
        .commit("old", 0, "old-command", &json!({"old":"exact"}), &[])
        .unwrap();
    let original = store.load_command_evidence("old", "old-command").unwrap();
    {
        let c = store.lock().unwrap();
        c.execute_batch("DROP TABLE ordinary_archive_active;DROP TABLE ordinary_archive_catalog;DROP TABLE ordinary_archive_turns;DELETE FROM storage_format_versions WHERE format='ordinary_archive_records';PRAGMA user_version=6;").unwrap();
    }
    let backup = dir.path().join("old.backup");
    store.backup_to(&backup).unwrap();
    let bytes = Sha256::digest(fs::read(&backup).unwrap());
    let restored = Store::restore_from(&backup, dir.path().join("new.db"), &KEY).unwrap();
    assert_eq!(
        restored
            .load_command_evidence("old", "old-command")
            .unwrap(),
        original
    );
    assert_eq!(
        restored
            .lock()
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        crate::SCHEMA_VERSION
    );
    assert_eq!(
        open_keyed(&backup, &KEY, true)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        6
    );
    assert_eq!(Sha256::digest(fs::read(&backup).unwrap()), bytes);
    assert!(restored.load_projection(ACTIVATION_KEY).unwrap().is_none());
}

fn present<T: std::fmt::Debug>(value: ArchiveRecordRead<T>) -> T {
    match value {
        ArchiveRecordRead::Present(value) => value,
        other => panic!("expected authenticated record: {other:?}"),
    }
}
impl Fixture {
    fn current<T: serde::de::DeserializeOwned>(&self, key: &str) -> (u64, T) {
        let value = self.store.load_projection(key).unwrap().unwrap();
        (value.revision, serde_json::from_value(value.value).unwrap())
    }
    fn close_current(&self, clear_active: bool) {
        let (header_revision, mut header) = self.current::<IndexedConversationRecord>(
            &conversation_key(self.spec.project_id, self.spec.conversation_id),
        );
        let (turn_revision, mut turn) =
            self.current::<IndexedTurnRecord>(&self.request.identity.turn_key());
        turn.closed = true;
        header.closed_through_ordinal = turn.ordinal;
        let mut changes = vec![
            ArchiveRecordChange::Conversation {
                expected_revision: header_revision,
                record: header,
            },
            ArchiveRecordChange::Turn {
                expected_revision: turn_revision,
                record: turn,
            },
        ];
        if clear_active {
            let key = format!(
                "{NAMESPACE}active.{}.{}",
                self.spec.project_id, self.spec.conversation_id
            );
            let (revision, mut active) = self.current::<ActiveTurnRecord>(&key);
            active.identity = None;
            changes.push(ArchiveRecordChange::ActiveTurn {
                expected_revision: revision,
                record: active,
            });
        }
        self.update(Uuid::new_v4(), &changes).unwrap();
    }
    fn next_request(&mut self, new_conversation: bool) {
        let old = self.request.identity.clone();
        let identity = RequestIdentity {
            request_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            conversation_id: if new_conversation {
                Uuid::new_v4()
            } else {
                old.conversation_id
            },
            ..old
        };
        let (header_revision, mut header) = if new_conversation {
            let (_, mut header) = self.current::<IndexedConversationRecord>(&conversation_key(
                identity.project_id,
                self.spec.conversation_id,
            ));
            header.conversation_id = identity.conversation_id;
            header.last_turn_ordinal = 0;
            header.closed_through_ordinal = 0;
            header.first_turn = None;
            (0, header)
        } else {
            self.current::<IndexedConversationRecord>(&conversation_key(
                identity.project_id,
                identity.conversation_id,
            ))
        };
        header.last_turn_ordinal += 1;
        header.catalog.updated_at += 1;
        if header.first_turn.is_none() {
            header.first_turn = Some(identity.clone());
        }
        let active_key = format!(
            "{NAMESPACE}active.{}.{}",
            identity.project_id, identity.conversation_id
        );
        let active_revision = self
            .store
            .load_projection(&active_key)
            .unwrap()
            .map_or(0, |projection| projection.revision);
        self.changes = vec![
            ArchiveRecordChange::Conversation {
                expected_revision: header_revision,
                record: header.clone(),
            },
            ArchiveRecordChange::Turn {
                expected_revision: 0,
                record: IndexedTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    identity: identity.clone(),
                    body: self
                        .blobs
                        .put(format!("turn {}", header.last_turn_ordinal).as_bytes())
                        .unwrap(),
                    ordinal: header.last_turn_ordinal,
                    closed: false,
                },
            },
            ArchiveRecordChange::ActiveTurn {
                expected_revision: active_revision,
                record: ActiveTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: identity.project_id,
                    conversation_id: identity.conversation_id,
                    identity: Some(identity.clone()),
                },
            },
        ];
        let RequestClaimInspection::UnusedAtRoot { revision, .. } = self
            .store
            .inspect_request_claim(identity.project_id, identity.request_id)
            .unwrap()
        else {
            panic!("new uuid")
        };
        self.spec.request_id = identity.request_id;
        self.spec.turn_id = identity.turn_id;
        self.spec.conversation_id = identity.conversation_id;
        self.spec.expected_root_revision = revision;
        self.request = ProtectedRequestRecord {
            format: FORMAT,
            identity,
            provenance: RequestProvenance::Live,
            publication_digest: None,
        };
    }
    fn catalog_query(&self) -> ArchiveCatalogQuery {
        ArchiveCatalogQuery {
            project_ids: vec![self.spec.project_id],
            query: String::new(),
            provider: None,
            conversation_id: None,
            limit: 10,
            cursor: None,
        }
    }
}

#[test]
fn exact_headers_domains_and_active_controls_are_independent_of_loaded_history() {
    let f = Fixture::new(true);
    f.publish().unwrap();
    let domain = ArchiveDomainRecord {
        legacy_source: None,
        format: INDEXED_RECORD_FORMAT,
        kind: ArchiveDomainKind::SourceSettlement,
        project_id: f.spec.project_id,
        id: f.spec.turn_id,
        body: f.blobs.put(b"original source settlement").unwrap(),
    };
    f.update(
        Uuid::new_v4(),
        &[ArchiveRecordChange::Domain {
            expected_revision: 0,
            record: domain.clone(),
        }],
    )
    .unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let header = present(
        f.store
            .read_archive_conversation(&gate, &f.blobs, f.spec.project_id, f.spec.conversation_id)
            .unwrap(),
    );
    assert_eq!(header.record.first_turn, Some(f.request.identity.clone()));
    assert_eq!(header.record.last_turn_ordinal, 1);
    assert_eq!(header.record.closed_through_ordinal, 0);
    let active = present(
        f.store
            .read_archive_active_turn(&gate, f.spec.project_id, f.spec.conversation_id)
            .unwrap(),
    );
    assert_eq!(active.record.identity, Some(f.request.identity.clone()));
    let read = present(
        f.store
            .read_archive_domain(&gate, &f.blobs, domain.kind, domain.project_id, domain.id)
            .unwrap(),
    );
    assert_eq!(read.body, b"original source settlement");
    assert!(matches!(
        f.store
            .read_archive_domain(
                &gate,
                &f.blobs,
                domain.kind,
                domain.project_id,
                Uuid::new_v4()
            )
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
}

#[test]
fn frozen_tail_cursor_survives_new_turns_and_active_body_updates_but_rejects_scope_changes() {
    let mut f = Fixture::new(true);
    f.publish().unwrap();
    let first = f.request.identity.clone();
    f.close_current(true);
    f.next_request(false);
    f.publish().unwrap();
    f.close_current(true);
    f.next_request(false);
    f.publish().unwrap();
    f.close_current(true);
    let mut query = ArchiveTurnPageRequest {
        project_id: f.spec.project_id,
        conversation_id: f.spec.conversation_id,
        limit: 1,
        cursor: None,
    };
    let page = {
        let gate = f.store.dispatch_guard().unwrap();
        present(f.store.archive_turn_page(&gate, &f.blobs, &query).unwrap())
    };
    assert_eq!(page.through_ordinal, 3);
    assert_eq!(page.turns[0].record.ordinal, 3);
    query.cursor = page.next_cursor;
    f.next_request(false);
    f.publish().unwrap();
    f.update(Uuid::new_v4(), &[f.update_turn()]).unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let page = present(f.store.archive_turn_page(&gate, &f.blobs, &query).unwrap());
    assert_eq!(page.through_ordinal, 3);
    assert_eq!(page.turns[0].record.ordinal, 2);
    query.cursor = page.next_cursor;
    let page = present(f.store.archive_turn_page(&gate, &f.blobs, &query).unwrap());
    assert_eq!(page.turns[0].record.identity, first);
    assert!(page.next_cursor.is_none());
    query.conversation_id = Uuid::new_v4();
    assert!(matches!(
        f.store.archive_turn_page(&gate, &f.blobs, &query).unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    query.conversation_id = f.spec.conversation_id;
    query.limit = 2;
    assert!(matches!(
        f.store.archive_turn_page(&gate, &f.blobs, &query),
        Err(Error::InvalidInput)
    ));
}

#[test]
fn closed_page_does_not_release_original_active_owner_and_startup_index_stays_bounded() {
    let mut f = Fixture::new(true);
    f.publish().unwrap();
    let original = f.request.identity.clone();
    f.close_current(false);
    let gate = f.store.dispatch_guard().unwrap();
    let page = present(
        f.store
            .archive_active_page(
                &gate,
                &ArchiveActivePageQuery {
                    project_ids: vec![f.spec.project_id],
                    limit: 1,
                    cursor: None,
                },
            )
            .unwrap(),
    );
    assert_eq!(page.entries.len(), 1);
    assert_eq!(page.entries[0].record.identity, Some(original));
    assert!(page.next_cursor.is_none());
    let turn = present(
        f.store
            .archive_turn_page(
                &gate,
                &f.blobs,
                &ArchiveTurnPageRequest {
                    project_id: f.spec.project_id,
                    conversation_id: f.spec.conversation_id,
                    limit: 1,
                    cursor: None,
                },
            )
            .unwrap(),
    );
    assert!(turn.turns[0].record.closed);
    let latest = present(
        f.store
            .read_archive_latest_turn(&gate, &f.blobs, f.spec.project_id, f.spec.conversation_id)
            .unwrap(),
    );
    assert_eq!(latest.turn.unwrap().record, turn.turns[0].record);
    drop(gate);
    f.next_request(false);
    assert!(f.publish().is_err());
    assert!(matches!(
        f.store
            .inspect_request_claim(f.spec.project_id, f.spec.request_id)
            .unwrap(),
        RequestClaimInspection::UnusedAtRoot { .. }
    ));
}

#[test]
fn catalogue_and_active_index_missing_rows_or_changed_locators_require_repair() {
    for damage in [
        "catalog-missing",
        "catalog-locator",
        "catalog-title",
        "active-missing",
        "active-locator",
    ] {
        let f = Fixture::new(true);
        f.publish().unwrap();
        {
            let c = f.store.lock().unwrap();
            match damage {
                "catalog-missing" => {
                    c.execute("DELETE FROM ordinary_archive_catalog", [])
                        .unwrap();
                }
                "catalog-locator" => {
                    c.execute("UPDATE ordinary_archive_catalog SET record_revision=2", [])
                        .unwrap();
                }
                "catalog-title" => {
                    c.execute(
                        "UPDATE ordinary_archive_catalog SET title='forged title'",
                        [],
                    )
                    .unwrap();
                }
                "active-missing" => {
                    c.execute("DELETE FROM ordinary_archive_active", [])
                        .unwrap();
                }
                _ => {
                    c.execute(
                        "UPDATE ordinary_archive_active SET request_id=?1",
                        [Uuid::new_v4().to_string()],
                    )
                    .unwrap();
                }
            }
        }
        let gate = f.store.dispatch_guard().unwrap();
        if damage.starts_with("catalog") {
            assert!(
                matches!(
                    f.store
                        .archive_catalog_page(&gate, &f.catalog_query())
                        .unwrap(),
                    ArchiveRecordRead::RecoveryRequired {
                        reason: RecoveryReason::DiscoveryRepairRequired
                    }
                ),
                "{damage}"
            );
        } else {
            assert!(
                matches!(
                    f.store
                        .archive_active_page(
                            &gate,
                            &ArchiveActivePageQuery {
                                project_ids: vec![f.spec.project_id],
                                limit: 10,
                                cursor: None
                            }
                        )
                        .unwrap(),
                    ArchiveRecordRead::RecoveryRequired {
                        reason: RecoveryReason::DiscoveryRepairRequired
                    }
                ),
                "{damage}"
            );
        }
        drop(gate);
        assert!(matches!(
            f.read().unwrap(),
            ExactRequestRead::Present { .. }
        ));
    }
}

#[test]
fn scoped_catalog_filter_and_cursor_authentication_preserve_native_project_boundaries() {
    let mut f = Fixture::new(true);
    f.publish().unwrap();
    f.close_current(true);
    f.next_request(true);
    f.publish().unwrap();
    let mut query = f.catalog_query();
    query.limit = 1;
    let page = {
        let gate = f.store.dispatch_guard().unwrap();
        present(f.store.archive_catalog_page(&gate, &query).unwrap())
    };
    assert_eq!(page.entries.len(), 1);
    query.cursor = page.next_cursor;
    assert!(query.cursor.is_some());
    f.update(Uuid::new_v4(), &[f.update_turn()]).unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let second = present(f.store.archive_catalog_page(&gate, &query).unwrap());
    assert_eq!(second.entries.len(), 1);
    assert!(second.next_cursor.is_none());
    assert_ne!(
        second.entries[0].record.conversation_id,
        page.entries[0].record.conversation_id
    );
    let mut wrong = query.clone();
    wrong.project_ids = vec![Uuid::new_v4()];
    assert!(matches!(
        f.store.archive_catalog_page(&gate, &wrong),
        Err(Error::InvalidInput)
    ));
    let mut forged = query.clone();
    forged.cursor.as_mut().unwrap().push('0');
    assert!(matches!(
        f.store.archive_catalog_page(&gate, &forged),
        Err(Error::InvalidInput)
    ));
    let mut filter = f.catalog_query();
    filter.query = "%_".into();
    let empty = present(f.store.archive_catalog_page(&gate, &filter).unwrap());
    assert!(empty.entries.is_empty());
    filter.query = "PRIVATE".into();
    assert_eq!(
        present(f.store.archive_catalog_page(&gate, &filter).unwrap())
            .entries
            .len(),
        2
    );
}

#[test]
fn closed_history_gap_missing_head_and_changed_lifecycle_fail_closed() {
    for damage in ["index-gap", "missing-head", "lifecycle"] {
        let f = Fixture::new(true);
        f.publish().unwrap();
        f.close_current(true);
        if damage == "lifecycle" {
            f.store.commit_with_inventory(&f.spec.lifecycle_guard.key,0,"deleting",&json!({"schema_version":1,"project_id":f.spec.project_id,"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&f.spec.project_id.to_string(),0)).unwrap();
        } else {
            let c = f.store.lock().unwrap();
            c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
            if damage == "index-gap" {
                c.execute("DELETE FROM ordinary_archive_turns", []).unwrap();
            } else {
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [f.request.identity.turn_key()],
                )
                .unwrap();
            }
        }
        let gate = f.store.dispatch_guard().unwrap();
        assert!(
            matches!(
                f.store
                    .archive_turn_page(
                        &gate,
                        &f.blobs,
                        &ArchiveTurnPageRequest {
                            project_id: f.spec.project_id,
                            conversation_id: f.spec.conversation_id,
                            limit: 1,
                            cursor: None
                        }
                    )
                    .unwrap(),
                ArchiveRecordRead::RecoveryRequired { .. }
            ),
            "{damage}"
        );
    }
}

#[test]
fn old_request_cannot_rewrite_another_conversation_or_clear_newer_active_pointer() {
    let mut f = Fixture::new(true);
    f.publish().unwrap();
    let old = f.spec.request_id;
    f.close_current(true);
    f.next_request(false);
    f.publish().unwrap();
    let (revision, mut active) = f.current::<ActiveTurnRecord>(&format!(
        "{NAMESPACE}active.{}.{}",
        f.spec.project_id, f.spec.conversation_id
    ));
    active.identity = None;
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store.publish_archive_update(
            &gate,
            &f.blobs,
            Uuid::new_v4(),
            old,
            f.spec.project_id,
            &[ArchiveRecordChange::ActiveTurn {
                expected_revision: revision,
                record: active
            }],
            &[]
        ),
        Err(Error::InvalidInput)
    ));
    drop(gate);
    let mut header = match f.changes[0].clone() {
        ArchiveRecordChange::Conversation { record, .. } => record,
        _ => unreachable!(),
    };
    header.conversation_id = Uuid::new_v4();
    header.first_turn = None;
    header.last_turn_ordinal = 0;
    header.closed_through_ordinal = 0;
    assert!(matches!(
        f.update(
            Uuid::new_v4(),
            &[ArchiveRecordChange::Conversation {
                expected_revision: 0,
                record: header
            }]
        ),
        Err(Error::InvalidInput)
    ));
}

#[test]
fn update_faults_rollback_and_lost_ack_replays_original_after_body_cleanup() {
    for stop in [
        observation::CommitBoundary::EventStaged,
        observation::CommitBoundary::ProjectionStaged,
        observation::CommitBoundary::BeforeCommit,
        observation::CommitBoundary::Committed,
    ] {
        let f = Fixture::new(true);
        f.publish().unwrap();
        let changes = [f.update_turn()];
        let id = Uuid::new_v4();
        let gate = f.store.dispatch_guard().unwrap();
        let result = f.store.publish_archive_update_observed(
            &gate,
            &f.blobs,
            id,
            f.spec.request_id,
            f.spec.project_id,
            &changes,
            &[],
            |stage| {
                if stage == stop {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.is_err());
        drop(gate);
        let revision = f
            .store
            .load_projection(&f.request.identity.turn_key())
            .unwrap()
            .unwrap()
            .revision;
        if stop == observation::CommitBoundary::Committed {
            assert_eq!(revision, 2);
            let reference = changes[0].body().unwrap();
            fs::remove_file(
                f.dir
                    .path()
                    .join("blobs")
                    .join(format!("{}.blob", reference.hash)),
            )
            .unwrap();
            assert!(f.update(id, &changes).unwrap().receipt.duplicate);
        } else {
            assert_eq!(revision, 1);
            assert!(f
                .store
                .load_projection(&publication_key(id))
                .unwrap()
                .is_none());
            assert!(!f.update(id, &changes).unwrap().receipt.duplicate);
        }
    }
}

#[test]
fn redacted_claim_recovery_survives_binding_event_and_body_cleanup() {
    let f = Fixture::new(true);
    f.publish().unwrap();
    f.store.commit_with_inventory(&f.spec.lifecycle_guard.key,0,"deleting",&json!({"schema_version":1,"project_id":f.spec.project_id,"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&f.spec.project_id.to_string(),0)).unwrap();
    f.store
        .tombstone_ordinary_archive_request(f.spec.project_id, f.spec.request_id)
        .unwrap();
    {
        let c = f.store.lock().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        c.execute("DELETE FROM events WHERE kind=?1", [BINDING_EVENT])
            .unwrap();
        for change in &f.changes {
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [change.key()],
            )
            .unwrap();
            if let Some(reference) = change.body() {
                fs::remove_file(
                    f.dir
                        .path()
                        .join("blobs")
                        .join(format!("{}.blob", reference.hash)),
                )
                .unwrap();
            }
        }
    }
    assert!(matches!(
        f.read().unwrap(),
        ExactRequestRead::Redacted { .. }
    ));
    assert!(matches!(
        f.publish().unwrap(),
        RequestClaimCommit::Existing { .. }
    ));
}

#[test]
fn concurrent_original_claims_publish_once_and_concurrent_revisions_cannot_both_win() {
    let f = Fixture::new(true);
    let second = Store::open(f.dir.path().join("records.db"), &KEY).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let (one, two) = std::thread::scope(|scope| {
        let run = |store: &Store| {
            barrier.wait();
            let gate = store.dispatch_guard().unwrap();
            match store
                .publish_fresh_archive_request(
                    &gate,
                    &f.blobs,
                    &f.spec,
                    &f.request,
                    &f.changes,
                    &[],
                )
                .unwrap()
            {
                RequestClaimCommit::Fresh { .. } => true,
                RequestClaimCommit::Existing { .. } => false,
            }
        };
        let first_store = &f.store;
        let second_store = &second;
        let one = scope.spawn(move || run(first_store));
        let two = scope.spawn(move || run(second_store));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_ne!(one, two);
    let changes = [f.update_turn()];
    let barrier = std::sync::Barrier::new(2);
    let (one, two) = std::thread::scope(|scope| {
        let run = |store: &Store| {
            barrier.wait();
            let gate = store.dispatch_guard().unwrap();
            store
                .publish_archive_update(
                    &gate,
                    &f.blobs,
                    Uuid::new_v4(),
                    f.spec.request_id,
                    f.spec.project_id,
                    &changes,
                    &[],
                )
                .is_ok()
        };
        let first_store = &f.store;
        let second_store = &second;
        let one = scope.spawn(move || run(first_store));
        let two = scope.spawn(move || run(second_store));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_ne!(one, two);
    assert_eq!(
        f.store
            .load_projection(&f.request.identity.turn_key())
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    assert!(matches!(
        f.read().unwrap(),
        ExactRequestRead::Present { .. }
    ));
}

#[test]
fn closed_pages_bound_aggregate_body_bytes_and_reopen_preserves_original_proofs() {
    let mut f = Fixture::new(true);
    if let ArchiveRecordChange::Turn { record, .. } = &mut f.changes[1] {
        record.body = f.blobs.put(&vec![b'x'; 5 * 1024 * 1024]).unwrap();
    }
    f.publish().unwrap();
    f.close_current(true);
    f.next_request(false);
    if let ArchiveRecordChange::Turn { record, .. } = &mut f.changes[1] {
        record.body = f.blobs.put(&vec![b'y'; 5 * 1024 * 1024]).unwrap();
    }
    f.publish().unwrap();
    f.close_current(true);
    let reopened = Store::open(f.dir.path().join("records.db"), &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    let mut query = ArchiveTurnPageRequest {
        project_id: f.spec.project_id,
        conversation_id: f.spec.conversation_id,
        limit: 100,
        cursor: None,
    };
    let first = present(reopened.archive_turn_page(&gate, &f.blobs, &query).unwrap());
    assert_eq!(first.turns.len(), 1);
    assert_eq!(first.turns[0].body.len(), 5 * 1024 * 1024);
    query.cursor = first.next_cursor;
    let last = present(reopened.archive_turn_page(&gate, &f.blobs, &query).unwrap());
    assert_eq!(last.turns.len(), 1);
    assert!(last.next_cursor.is_none());
}

#[test]
fn active_index_pages_detect_a_removed_tail_and_do_not_invalidate_on_body_updates() {
    let mut f = Fixture::new(true);
    f.publish().unwrap();
    f.next_request(true);
    f.publish().unwrap();
    let mut query = ArchiveActivePageQuery {
        project_ids: vec![f.spec.project_id],
        limit: 1,
        cursor: None,
    };
    let page = {
        let gate = f.store.dispatch_guard().unwrap();
        present(f.store.archive_active_page(&gate, &query).unwrap())
    };
    assert_eq!(page.entries.len(), 1);
    query.cursor = page.next_cursor;
    assert!(query.cursor.is_some());
    f.update(Uuid::new_v4(), &[f.update_turn()]).unwrap();
    let last = {
        let gate = f.store.dispatch_guard().unwrap();
        present(f.store.archive_active_page(&gate, &query).unwrap())
    };
    assert_eq!(last.entries.len(), 1);
    assert!(last.next_cursor.is_none());
    {
        let c = f.store.lock().unwrap();
        c.execute(
            "DELETE FROM ordinary_archive_active WHERE project_id=?1 AND conversation_id=?2",
            params![
                last.entries[0].record.project_id.to_string(),
                last.entries[0].record.conversation_id.to_string()
            ],
        )
        .unwrap();
    }
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store.archive_active_page(&gate, &query).unwrap(),
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::DiscoveryRepairRequired
        }
    ));
}

#[test]
fn empty_imported_header_is_valid_but_fresh_request_cannot_skip_first_turn_identity() {
    let mut f = Fixture::new(true);
    let ArchiveRecordChange::Conversation { record, .. } = &mut f.changes[0] else {
        unreachable!()
    };
    record.first_turn = None;
    record.last_turn_ordinal = 0;
    record.closed_through_ordinal = 0;
    record.validate().unwrap();
    assert!(matches!(f.publish(), Err(Error::InvalidInput)));
    f.assert_unused();
}

#[test]
fn empty_project_metadata_has_original_proof_but_never_occupies_a_request() {
    let mut f = Fixture::new(true);
    let mut changes = f.changes.clone();
    changes.retain(|change| !matches!(change, ArchiveRecordChange::Turn { .. }));
    for change in &mut changes {
        match change {
            ArchiveRecordChange::Conversation { record, .. } => {
                record.last_turn_ordinal = 0;
                record.first_turn = None;
            }
            ArchiveRecordChange::ActiveTurn { record, .. } => record.identity = None,
            _ => unreachable!(),
        }
    }
    let id = Uuid::new_v4();
    let gate = f.store.dispatch_guard().unwrap();
    let receipt = f
        .store
        .publish_archive_project_metadata(&gate, &f.blobs, id, f.spec.project_id, &changes, &[])
        .unwrap();
    assert!(!receipt.receipt.duplicate);
    assert!(
        f.store
            .publish_archive_project_metadata(&gate, &f.blobs, id, f.spec.project_id, &changes, &[])
            .unwrap()
            .receipt
            .duplicate
    );
    let header = present(
        f.store
            .read_archive_conversation(&gate, &f.blobs, f.spec.project_id, f.spec.conversation_id)
            .unwrap(),
    );
    assert_eq!(header.record.last_turn_ordinal, 0);
    assert!(header.record.first_turn.is_none());
    let latest = present(
        f.store
            .read_archive_latest_turn(&gate, &f.blobs, f.spec.project_id, f.spec.conversation_id)
            .unwrap(),
    );
    assert!(latest.turn.is_none());
    assert_eq!(latest.epoch, header.epoch);
    assert_eq!(latest.lifecycle_revision, header.lifecycle_revision);
    assert_eq!(latest.conversation_revision, header.revision);
    assert!(present(
        f.store
            .read_archive_active_turn(&gate, f.spec.project_id, f.spec.conversation_id)
            .unwrap()
    )
    .record
    .identity
    .is_none());
    let active = present(
        f.store
            .archive_active_page(
                &gate,
                &ArchiveActivePageQuery {
                    project_ids: vec![f.spec.project_id],
                    limit: 10,
                    cursor: None,
                },
            )
            .unwrap(),
    );
    assert!(active.entries.is_empty());
    drop(gate);
    assert!(matches!(
        f.store
            .inspect_request_claim(f.spec.project_id, f.spec.request_id)
            .unwrap(),
        RequestClaimInspection::UnusedAtRoot { .. }
    ));
    for change in &mut f.changes {
        match change {
            ArchiveRecordChange::Conversation {
                expected_revision, ..
            }
            | ArchiveRecordChange::ActiveTurn {
                expected_revision, ..
            } => *expected_revision = 1,
            _ => {}
        }
    }
    assert!(matches!(
        f.publish().unwrap(),
        RequestClaimCommit::Fresh { .. }
    ));
}

#[test]
fn project_metadata_cannot_publish_turns_clear_original_owner_or_rewrite_nonempty_history() {
    let f = Fixture::new(true);
    f.publish().unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store.publish_archive_project_metadata(
            &gate,
            &f.blobs,
            Uuid::new_v4(),
            f.spec.project_id,
            &[f.update_turn()],
            &[]
        ),
        Err(Error::InvalidInput)
    ));
    let (revision, mut active) = f.current::<ActiveTurnRecord>(&format!(
        "{NAMESPACE}active.{}.{}",
        f.spec.project_id, f.spec.conversation_id
    ));
    active.identity = None;
    assert!(matches!(
        f.store.publish_archive_project_metadata(
            &gate,
            &f.blobs,
            Uuid::new_v4(),
            f.spec.project_id,
            &[ArchiveRecordChange::ActiveTurn {
                expected_revision: revision,
                record: active
            }],
            &[]
        ),
        Err(Error::InvalidInput)
    ));
    let (revision, mut header) = f.current::<IndexedConversationRecord>(&conversation_key(
        f.spec.project_id,
        f.spec.conversation_id,
    ));
    header.last_turn_ordinal = 0;
    header.first_turn = None;
    assert!(matches!(
        f.store.publish_archive_project_metadata(
            &gate,
            &f.blobs,
            Uuid::new_v4(),
            f.spec.project_id,
            &[ArchiveRecordChange::Conversation {
                expected_revision: revision,
                record: header
            }],
            &[]
        ),
        Err(Error::InvalidInput)
    ));
}

#[test]
fn exact_latest_turn_includes_active_body_outside_closed_history_pages() {
    let f = Fixture::new(true);
    f.publish().unwrap();
    f.update(Uuid::new_v4(), &[f.update_turn()]).unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let history = present(
        f.store
            .archive_turn_page(
                &gate,
                &f.blobs,
                &ArchiveTurnPageRequest {
                    project_id: f.spec.project_id,
                    conversation_id: f.spec.conversation_id,
                    limit: 10,
                    cursor: None,
                },
            )
            .unwrap(),
    );
    assert!(history.turns.is_empty());
    let latest = present(
        f.store
            .read_archive_latest_turn(&gate, &f.blobs, f.spec.project_id, f.spec.conversation_id)
            .unwrap(),
    );
    assert_eq!(latest.epoch, f.spec.epoch);
    assert_eq!(latest.lifecycle_revision, 0);
    let turn = latest.turn.unwrap();
    assert_eq!(turn.record.identity, f.request.identity);
    assert_eq!(turn.record.ordinal, 1);
    assert!(!turn.record.closed);
    assert_eq!(turn.revision, 2);
    assert!(String::from_utf8(turn.body).unwrap().contains("answer"));
}
#[test]
fn exact_latest_turn_refuses_missing_and_tampered_locator() {
    for corruption in [
        "DELETE FROM ordinary_archive_turns",
        "UPDATE ordinary_archive_turns SET closed=1",
        "UPDATE ordinary_archive_turns SET record_revision=record_revision+1",
        "UPDATE ordinary_archive_turns SET ordinal=ordinal+1",
    ] {
        let f = Fixture::new(true);
        f.publish().unwrap();
        f.store.lock().unwrap().execute(corruption, []).unwrap();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(matches!(
            f.store
                .read_archive_latest_turn(
                    &gate,
                    &f.blobs,
                    f.spec.project_id,
                    f.spec.conversation_id
                )
                .unwrap(),
            ArchiveRecordRead::RecoveryRequired { .. }
        ));
    }
}

#[test]
fn record_and_discovery_reads_reject_activation_epoch_outside_authenticated_claim_root() {
    let f = Fixture::new(true);
    f.publish().unwrap();
    let owner = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    f.store
        .commit_with_inventory(
            ACTIVATION_KEY,
            1,
            "inconsistent-activation-epoch",
            &serde_json::to_value(Activation {
                migration: None,
                format: INDEXED_RECORD_FORMAT,
                epoch: Uuid::new_v4(),
                manifest_digest: "a".repeat(64),
                checkpoint_digest: "b".repeat(64),
            })
            .unwrap(),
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
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store
            .read_archive_conversation(&gate, &f.blobs, f.spec.project_id, f.spec.conversation_id)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    assert!(matches!(
        f.store
            .read_archive_latest_turn(&gate, &f.blobs, f.spec.project_id, f.spec.conversation_id)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    assert!(matches!(
        f.store
            .read_archive_active_turn(&gate, f.spec.project_id, f.spec.conversation_id)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    assert!(matches!(
        f.store
            .archive_catalog_page(&gate, &f.catalog_query())
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
}

#[test]
fn read_only_original_update_receipt_does_not_publish_and_survives_body_cleanup() {
    let f = Fixture::new(true);
    f.publish().unwrap();
    let changes = [f.update_turn()];
    let publication = Uuid::new_v4();
    {
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .read_archive_update_receipt(
                &gate,
                publication,
                f.spec.request_id,
                f.spec.project_id,
                &changes,
                &[]
            )
            .unwrap()
            .is_none());
        assert!(f
            .store
            .load_projection(&publication_key(publication))
            .unwrap()
            .is_none());
    }
    let original = f.update(publication, &changes).unwrap();
    assert!(!original.receipt.duplicate);
    let reference = changes[0].body().unwrap();
    fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", reference.hash)),
    )
    .unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let read = f
        .store
        .read_archive_update_receipt(
            &gate,
            publication,
            f.spec.request_id,
            f.spec.project_id,
            &changes,
            &[],
        )
        .unwrap()
        .unwrap();
    assert_eq!(read.receipt.revision, original.receipt.revision);
    assert_eq!(read.receipt.first_sequence, original.receipt.first_sequence);
    assert!(read.receipt.duplicate);
    let changed = [f.changes[1].clone()];
    assert!(matches!(
        f.store.read_archive_update_receipt(
            &gate,
            publication,
            f.spec.request_id,
            f.spec.project_id,
            &changed,
            &[]
        ),
        Err(Error::IdempotencyConflict)
    ));
}

#[test]
fn read_only_update_receipt_refuses_missing_retained_original_after_reopen() {
    let f = Fixture::new(true);
    f.publish().unwrap();
    let changes = [f.update_turn()];
    let publication = Uuid::new_v4();
    f.update(publication, &changes).unwrap();
    let key = publication_key(publication);
    let connection = Connection::open(f.dir.path().join("records.db")).unwrap();
    connection
        .pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
        .unwrap();
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .unwrap();
    connection
        .execute("DELETE FROM commands WHERE command_id=?1", [&key])
        .unwrap();
    drop(connection);
    let reopened = Store::open(f.dir.path().join("records.db"), &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert!(reopened
        .read_archive_update_receipt(
            &gate,
            publication,
            f.spec.request_id,
            f.spec.project_id,
            &changes,
            &[]
        )
        .is_err());
}

#[test]
fn archive_batch_budget_counts_every_child_footprint_at_dependency_boundary() {
    let f = Fixture::new(false);
    let project = f.spec.project_id;
    let publication = Uuid::new_v4();
    let body = f.blobs.put(b"{}").unwrap();
    let changes = (0..8)
        .map(|_| ArchiveRecordChange::Domain {
            expected_revision: 0,
            record: ArchiveDomainRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: project,
                kind: ArchiveDomainKind::Handoff,
                id: Uuid::new_v4(),
                body: body.clone(),
                legacy_source: None,
            },
        })
        .collect::<Vec<_>>();
    let c = f.store.lock().unwrap();
    let batch = Batch::new(&c, &KEY, project, publication, None, &changes).unwrap();
    let children = batch.prepared().unwrap();
    assert_eq!(children.len(), 8);
    let value = json!({});
    let mut guards = (0..46)
        .map(|i| ProjectionGuard {
            key: format!("guard-{i:02}"),
            expected_revision: 0,
        })
        .collect::<Vec<_>>();
    let parent = commit_engine::PreparedCommit::new(
        "budget-parent",
        0,
        "budget-parent",
        &value,
        &[],
        &[],
        &guards,
        None,
        0,
    )
    .unwrap();
    // 46 guards + eight child primaries + nine private footprints + shared Q head.
    batch.check_budget(&parent, &children, 0).unwrap();
    drop(parent);
    guards.push(ProjectionGuard {
        key: "guard-overflow".into(),
        expected_revision: 0,
    });
    let parent = commit_engine::PreparedCommit::new(
        "budget-parent",
        0,
        "budget-parent",
        &value,
        &[],
        &[],
        &guards,
        None,
        0,
    )
    .unwrap();
    assert!(matches!(
        batch.check_budget(&parent, &children, 0),
        Err(Error::InvalidInput)
    ));
}

#[test]
fn census_update_and_metadata_parents_authenticate_original_children_after_head_and_body_loss() {
    use crate::commit_engine::execution_receipts::census_range::surfaces::AdapterOriginal;
    for metadata in [false, true] {
        let f = Fixture::new(true);
        let id = Uuid::new_v4();
        let name = if metadata {
            let mut changes = f.changes.clone();
            changes.retain(|v| !matches!(v, ArchiveRecordChange::Turn { .. }));
            for change in &mut changes {
                match change {
                    ArchiveRecordChange::Conversation { record, .. } => {
                        record.last_turn_ordinal = 0;
                        record.first_turn = None;
                    }
                    ArchiveRecordChange::ActiveTurn { record, .. } => record.identity = None,
                    _ => unreachable!(),
                }
            }
            let gate = f.store.dispatch_guard().unwrap();
            f.store
                .publish_archive_project_metadata(
                    &gate,
                    &f.blobs,
                    id,
                    f.spec.project_id,
                    &changes,
                    &[],
                )
                .unwrap();
            project_metadata::key(id)
        } else {
            f.publish().unwrap();
            f.update(id, &[f.update_turn()]).unwrap();
            publication_key(id)
        };
        let parent = f
            .store
            .authenticated_command_projection(&name, &name)
            .unwrap()
            .unwrap();
        let source = AdapterOriginal {
            primary: name.clone(),
            command: name.clone(),
            projection_json: serde_json::to_string(&parent.projection).unwrap(),
            result: parent.result,
            concerns_archive: true,
        };
        let original = f
            .store
            .load_command_evidence(&name, &name)
            .unwrap()
            .unwrap();
        let binding: PublicationBinding =
            serde_json::from_value(original.events[0].payload.clone()).unwrap();
        let mut bytes = 0usize;
        let joined = {
            let c = f.store.lock().unwrap();
            let before = c.total_changes();
            let joined = census::other_parent(&c, &KEY, &source, &mut |n| {
                bytes += n;
                Ok(())
            })
            .unwrap();
            joined.validate().unwrap();
            let value = serde_json::to_value(&joined).unwrap();
            assert_eq!(value["graph"]["publication"], id.to_string());
            assert_eq!(
                value["graph"]["children"].as_array().unwrap().len(),
                binding.records.len()
            );
            let mut remaining = bytes;
            let mut charge = |n| {
                remaining = remaining.checked_sub(n).ok_or(Error::InvalidInput)?;
                Ok(())
            };
            assert_eq!(
                census::other_parent(&c, &KEY, &source, &mut charge).unwrap(),
                joined
            );
            assert!(census::other_parent(&c, &KEY, &source, &mut charge).is_err());
            assert!(census::other_parent(&c, &[117; 32], &source, &mut |_| Ok(())).is_err());
            assert_eq!(before, c.total_changes());
            joined
        };
        // Updating the current head cannot replace or erase this exact history.
        let child = &binding.records[0];
        f.store
            .commit_with_inventory(
                &child.key,
                child.expected_revision + 1,
                "later-publication-child-head",
                &json!({"later":true}),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: child.attribution.clone(),
                    command: child.attribution.clone(),
                    companions: Default::default(),
                    events: vec![],
                },
            )
            .unwrap();
        for bound in &binding.records {
            if let Some(value) = bound.projection.get("body") {
                if !value.is_null() {
                    let body: BlobRef = serde_json::from_value(value.clone()).unwrap();
                    let path = f
                        .dir
                        .path()
                        .join("blobs")
                        .join(format!("{}.blob", body.hash));
                    if path.exists() {
                        std::fs::remove_file(path).unwrap();
                    }
                    assert!(f.blobs.get(&body).is_err());
                }
            }
        }
        let c = f.store.lock().unwrap();
        assert_eq!(
            census::other_parent(&c, &KEY, &source, &mut |_| Ok(())).unwrap(),
            joined
        );
        let child_original = inventory::authenticated_command_projection_bounded_in(
            &c,
            &child.key,
            &child.command_id,
            1024 * 1024,
        )
        .unwrap()
        .unwrap();
        let selected = AdapterOriginal {
            primary: child.key.clone(),
            command: child.command_id.clone(),
            projection_json: serde_json::to_string(&child_original.projection).unwrap(),
            result: child_original.result,
            concerns_archive: true,
        };
        let mut spent = 0usize;
        let reverse = census::other_child(&c, &KEY, &selected, &mut |n| {
            spent += n;
            Ok(())
        })
        .unwrap()
        .unwrap();
        reverse.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&reverse).unwrap()["parent"],
            serde_json::to_value(&joined).unwrap()
        );
        assert_eq!(serde_json::to_value(&reverse).unwrap()["ordinal"], 0);
        let mut remaining = spent;
        let mut charge = |n| {
            remaining = remaining.checked_sub(n).ok_or(Error::InvalidInput)?;
            Ok(())
        };
        assert_eq!(
            census::other_child(&c, &KEY, &selected, &mut charge)
                .unwrap()
                .unwrap(),
            reverse
        );
        assert!(census::other_child(&c, &KEY, &selected, &mut charge).is_err());
        let mut alias = AdapterOriginal {
            primary: selected.primary.clone(),
            command: format!("ordinary-record:{id}:00"),
            projection_json: selected.projection_json.clone(),
            result: selected.result.clone(),
            concerns_archive: true,
        };
        assert!(census::other_child(&c, &KEY, &alias, &mut |_| Ok(())).is_err());
        alias.command = selected.command.clone();
        alias.projection_json = "{}".into();
        assert!(census::other_child(&c, &KEY, &alias, &mut |_| Ok(())).is_err());
        let mut changed = AdapterOriginal {
            primary: source.primary.clone(),
            command: source.command.clone(),
            projection_json: source.projection_json.clone(),
            result: source.result.clone(),
            concerns_archive: true,
        };
        let mut value: Value = serde_json::from_str(&changed.projection_json).unwrap();
        value["bindingDigest"] = json!("f".repeat(64));
        changed.projection_json = serde_json::to_string(&value).unwrap();
        assert!(census::other_parent(&c, &KEY, &changed, &mut |_| Ok(())).is_err());
        c.pragma_update(None, "foreign_keys", false).unwrap();
        assert_eq!(
            c.execute(
                "DELETE FROM commands WHERE command_id=?1",
                [&child.command_id]
            )
            .unwrap(),
            1
        );
        assert!(census::other_parent(&c, &KEY, &source, &mut |_| Ok(())).is_err());
        assert!(census::other_child(&c, &KEY, &selected, &mut |_| Ok(())).is_err());
    }
}
