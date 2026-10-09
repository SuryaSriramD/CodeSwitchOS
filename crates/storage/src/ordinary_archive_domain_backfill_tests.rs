use super::*;
use serde_json::json;
const KEY: [u8; 32] = [247; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    blobs: BlobStore,
    project: Uuid,
    turn: Uuid,
}
impl Fixture {
    fn new() -> Self {
        Self::with_domains(1)
    }
    fn with_domains(count: usize) -> Self {
        assert!((1..=3).contains(&count));
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("backfill.db"), &KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
        let (project, conversation, turn, request) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let mut originals = vec![(turn, request)];
        originals.extend((1..count).map(|_| (Uuid::new_v4(), Uuid::new_v4())));
        for revision in 0..2 {
            let turns = originals.iter().map(|(turn, request)| json!({
                "id":turn,"commandId":request,"phase":"interrupted","prompt":"original prompt"
            })).collect::<Vec<_>>();
            let settlements = originals
                .iter()
                .map(|(turn, _)| {
                    (
                        turn.to_string(),
                        json!({
                            "runId":turn,"workingCopy":{"projectId":project},"settled":revision==1
                        }),
                    )
                })
                .collect::<serde_json::Map<_, _>>();
            let value = json!({"conversations":[{"id":conversation,"projectId":project,"title":"original source","updatedAt":revision+1,"turns":turns}],"sourceSettlements":settlements});
            store
                .commit(
                    SourceNamespace::Journal.key(),
                    revision,
                    &format!("source-{revision}"),
                    &value,
                    &[],
                )
                .unwrap();
        }
        let gate = store.dispatch_guard().unwrap();
        store
            .begin_archive_migration(&gate, &"a".repeat(64), 0)
            .unwrap();
        while !store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
        {
            store.step_archive_migration_identities(&gate).unwrap();
        }
        while let Some(handle) = store.prepare_next_archive_body_item(&gate).unwrap() {
            let item = handle.item();
            let body = || blobs.put(item.canonical_body().unwrap()).unwrap();
            let mapped = match item.kind() {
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
                    body: body(),
                    catalog: CatalogMetadata {
                        title: title.clone(),
                        provider: *provider,
                        updated_at: *updated_at,
                        phase: *phase,
                        needs_attention: false,
                    },
                    last_turn_ordinal: *last_turn_ordinal,
                    first_turn: first_turn.clone(),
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
                    body: body(),
                    ordinal: *ordinal,
                    closed: *closed,
                })),
                ArchiveMigrationItemKind::ActiveTurn { .. } => {
                    ArchiveMappedBodyItem::Quarantine(ArchiveBodyQuarantine::OwnerEvidenceRequired)
                }
                ArchiveMigrationItemKind::Domain {
                    kind,
                    project_id: Some(project_id),
                    record_id: Some(id),
                    ..
                } => ArchiveMappedBodyItem::Domain(Box::new(ArchiveDomainRecord {
                    format: INDEXED_RECORD_FORMAT,
                    kind: *kind,
                    project_id: *project_id,
                    id: *id,
                    body: body(),
                    legacy_source: None,
                })),
                _ => panic!("unexpected source item"),
            };
            store
                .publish_archive_body_item(&gate, &blobs, &handle, &mapped)
                .unwrap();
        }
        // Real inventoried anchor/companion, deliberately only a storage fixture.
        // The callback below is a test stand-in, not native ownership validation.
        let app = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        };
        let companion = "project.activity.registry.v1";
        store
            .commit_with_inventory_with_dispatch(
                &gate,
                "project.activity.commit-head.v1",
                0,
                "fixture-activity",
                &json!({"registryRevision":1}),
                &[],
                &[ProjectionUpdate {
                    key: companion.into(),
                    expected_revision: 0,
                    value: json!({"fixture":true}),
                }],
                &[],
                &CommitInventory {
                    primary: app.clone(),
                    command: app.clone(),
                    companions: BTreeMap::from([(companion.into(), app)]),
                    events: vec![],
                },
            )
            .unwrap();
        drop(gate);
        Self {
            _dir: dir,
            store,
            blobs,
            project,
            turn,
        }
    }
    fn census(&self, gate: &DispatchGuard<'_>) -> accounting::ArchiveDomainOriginCensus {
        self.store
            .observe_archive_domain_origins(gate, &self.blobs)
            .unwrap()
    }
    fn intent(&self) -> ArchiveDomainOriginBackfillIntent {
        let gate = self.store.dispatch_guard().unwrap();
        let census = self.census(&gate);
        let index = census
            .records()
            .iter()
            .position(|entry| entry.record().kind == ArchiveDomainKind::SourceSettlement)
            .unwrap();
        let writers = self.store.observe_direct_chat_writer_keys(&gate).unwrap();
        let activity = self
            .store
            .authenticated_projection_from_latest_primary_with_dispatch(
                &gate,
                "project.activity.commit-head.v1",
                "project.activity.registry.v1",
            )
            .unwrap();
        self.store
            .prepare_archive_domain_origin_backfill(
                &gate,
                &self.blobs,
                census,
                index,
                ArchiveRequestDomain::SourceSettlement,
                writers,
                activity,
            )
            .unwrap()
    }
    fn publish(
        &self,
        intent: &ArchiveDomainOriginBackfillIntent,
    ) -> Result<ArchiveDomainOriginBackfillReceipt> {
        let gate = self.store.dispatch_guard()?;
        self.store.publish_archive_domain_origin_backfill(
            &gate,
            &self.blobs,
            intent,
            |entry, identity, _, _, _| {
                if entry
                    .original()
                    .is_none_or(|original| original.identity != *identity)
                {
                    return Err(Error::IntegrityFailed);
                }
                Ok(())
            },
        )
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM request_claim_roots)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
}
#[test]
fn backfill_binds_first_origin_and_separate_latest_historical_baseline_without_rewriting() {
    let f = Fixture::new();
    let intent = f.intent();
    let entry = &intent.census.records[intent.record_index];
    assert_eq!(entry.versions().len(), 2);
    assert_ne!(entry.first_command, entry.current_command);
    assert_ne!(entry.first_record.legacy_source, entry.record.legacy_source);
    let first = inventory::authenticated_command_projection_in(
        &f.store.lock().unwrap(),
        &entry.record.key(),
        &entry.first_command,
    )
    .unwrap()
    .unwrap();
    let current = inventory::authenticated_latest_projection_in(
        &f.store.lock().unwrap(),
        &entry.record.key(),
    )
    .unwrap()
    .unwrap();
    let before = f.counts();
    let receipt = f.publish(&intent).unwrap();
    assert!(!receipt.receipt.duplicate);
    assert_eq!(receipt.original_publication_id, entry.first_publication);
    assert_eq!(
        inventory::authenticated_command_projection_in(
            &f.store.lock().unwrap(),
            &entry.record.key(),
            &entry.first_command
        )
        .unwrap()
        .unwrap()
        .projection,
        first.projection
    );
    assert_eq!(
        inventory::authenticated_latest_projection_in(
            &f.store.lock().unwrap(),
            &entry.record.key()
        )
        .unwrap()
        .unwrap()
        .projection,
        current.projection
    );
    // Two original witnesses, each with its private footprint and protected Q.
    assert_eq!(f.counts().0, before.0 + 6);
    let c = f.store.lock().unwrap();
    let DomainOriginRead::Present { source, .. } = read_in(
        &c,
        &KEY,
        intent.identity(),
        &ArchiveRequestDomain::SourceSettlement,
    )
    .unwrap() else {
        panic!("backfilled source")
    };
    let source: DomainOriginSource = serde_json::from_value(source).unwrap();
    assert_eq!(source.legacy_source, entry.first_record.legacy_source);
    assert_eq!(source.current_legacy_source(), &entry.record.legacy_source);
    drop(c);
    assert_eq!(f.counts().1, before.1);
    assert_eq!(f.counts().2, before.2);
    let gate = f.store.dispatch_guard().unwrap();
    let view = f.census(&gate);
    assert!(view
        .records()
        .iter()
        .find(|entry| entry.record().id == f.turn)
        .unwrap()
        .has_origin());
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
}
#[test]
fn original_retry_survives_private_source_loss_without_callback_or_replacement() {
    let f = Fixture::new();
    let intent = f.intent();
    let first = f.publish(&intent).unwrap();
    {
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [intent.prepared.origin.source_key()],
        )
        .unwrap();
    }
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    let retry = f
        .store
        .publish_archive_domain_origin_backfill(&gate, &f.blobs, &intent, |_, _, _, _, _| {
            panic!("historical retry must not revalidate native/body inputs")
        })
        .unwrap();
    assert!(retry.receipt.duplicate);
    assert_eq!(retry.receipt.revision, first.receipt.revision);
    assert_eq!(f.counts(), before);
    assert!(f
        .store
        .load_projection(&intent.prepared.origin.source_key())
        .unwrap()
        .is_none());
}
#[test]
fn missing_first_parent_or_protected_original_never_returns_success() {
    for request in [false, true] {
        let f = Fixture::new();
        let intent = f.intent();
        f.publish(&intent).unwrap();
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if request {
                // Frozen seeds have a distinct immutable receipt UUID.
                c.execute(
                    "DELETE FROM commands WHERE projection_key=?1",
                    [intent.identity().request_key()],
                )
                .unwrap();
            } else {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [intent.original_publication_id().to_string()],
                )
                .unwrap();
            }
        }
        let before = f.counts();
        assert!(f.publish(&intent).is_err());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn backfill_atomic_fault_and_lost_ack_keep_original_identity() {
    for point in [
        observation::CommitBoundary::ProjectionStaged,
        observation::CommitBoundary::BeforeCommit,
        observation::CommitBoundary::Committed,
    ] {
        let f = Fixture::new();
        let intent = f.intent();
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .publish_domain_backfill_observed(
                &gate,
                &f.blobs,
                &intent,
                |_, _, _, _, _| Ok(()),
                |seen| if seen == point {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            )
            .is_err());
        drop(gate);
        if point != observation::CommitBoundary::Committed {
            assert_eq!(f.counts(), before);
        }
        let result = f.publish(&intent).unwrap();
        assert_eq!(
            result.receipt.duplicate,
            point == observation::CommitBoundary::Committed
        );
        assert_eq!(result.identity, *intent.identity());
    }
}
#[test]
fn source_change_after_prepare_or_native_callback_refusal_never_writes_origin() {
    for change in [false, true] {
        let f = Fixture::new();
        let intent = f.intent();
        if change {
            f.store
                .commit(
                    "ordinary.archive.v1.unknown.fixture",
                    0,
                    "later-source",
                    &json!({}),
                    &[],
                )
                .unwrap();
        }
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .publish_archive_domain_origin_backfill(&gate, &f.blobs, &intent, |_, _, _, _, _| {
                assert!(
                    !change,
                    "changed census must refuse before native validation"
                );
                Err(Error::InvalidInput)
            })
            .is_err());
        assert_eq!(f.counts(), before);
        assert!(f
            .store
            .load_projection(&intent.prepared.origin.key())
            .unwrap()
            .is_none());
    }
}
#[test]
fn foreign_guard_and_reopened_instance_cannot_reconstruct_backfill_authority() {
    let f = Fixture::new();
    let intent = f.intent();
    let other = Fixture::new();
    let gate = other.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .publish_archive_domain_origin_backfill(&gate, &f.blobs, &intent, |_, _, _, _, _| Ok(()))
        .is_err());
    drop(gate);
    let path = f._dir.path().join("backfill.db");
    drop(f.store);
    let reopened = Store::open(path, &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert!(reopened
        .publish_archive_domain_origin_backfill(&gate, &f.blobs, &intent, |_, _, _, _, _| Ok(()))
        .is_err());
}
#[test]
fn wrong_kind_and_opaque_key_cannot_prepare_witness() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let census = f.census(&gate);
    let entry = &census.records()[0];
    assert_eq!(entry.record().project_id, f.project);
    let c = f.store.lock().unwrap();
    assert!(prepare_in(
        &c,
        &KEY,
        &census,
        entry,
        &ArchiveRequestDomain::ParallelProposal {
            native_request_id: "opaque:Case/ suffix".into()
        }
    )
    .is_err());
}

#[test]
fn substituted_original_project_or_body_in_sealed_census_refuses_before_callback() {
    for change_body in [false, true] {
        let f = Fixture::new();
        let gate = f.store.dispatch_guard().unwrap();
        let mut census = f.census(&gate);
        if change_body {
            census.records[0].body.push(b' ');
        } else {
            census.records[0]
                .original
                .as_mut()
                .unwrap()
                .identity
                .project_id = Uuid::new_v4();
        }
        let writers = f.store.observe_direct_chat_writer_keys(&gate).unwrap();
        let activity = f
            .store
            .authenticated_projection_from_latest_primary_with_dispatch(
                &gate,
                "project.activity.commit-head.v1",
                "project.activity.registry.v1",
            )
            .unwrap();
        let before = f.counts();
        assert!(f
            .store
            .prepare_archive_domain_origin_backfill(
                &gate,
                &f.blobs,
                census,
                0,
                ArchiveRequestDomain::SourceSettlement,
                writers,
                activity
            )
            .is_err());
        assert_eq!(f.counts(), before);
    }
}

#[test]
fn absent_backfill_fields_preserve_existing_private_and_protected_record_bytes() {
    let identity = RequestIdentity {
        project_id: Uuid::new_v4(),
        conversation_id: Uuid::new_v4(),
        turn_id: Uuid::new_v4(),
        request_id: Uuid::new_v4(),
        descriptor_digest: "a".repeat(64),
    };
    let source = DomainOriginSource {
        format: ORIGIN_FORMAT,
        identity: identity.clone(),
        kind: ArchiveDomainKind::SourceSettlement,
        domain_id: identity.turn_id,
        original_key: identity.turn_id.to_string(),
        legacy_source: None,
        backfill: None,
    };
    let old_source = json!({
        "format": ORIGIN_FORMAT, "identity": identity,
        "kind": ArchiveDomainKind::SourceSettlement,
        "domainId": identity.turn_id, "originalKey": identity.turn_id.to_string()
    });
    assert_eq!(
        serde_json::to_vec(&source).unwrap(),
        serde_json::to_vec(&serde_json::from_value::<DomainOriginSource>(old_source).unwrap())
            .unwrap()
    );
    let serialized = serde_json::to_value(&source).unwrap();
    assert!(serialized.get("backfill").is_none());
    let origin = DomainOriginRecord {
        format: ORIGIN_FORMAT,
        epoch: Uuid::new_v4(),
        identity: identity.clone(),
        kind: source.kind,
        domain_id: source.domain_id,
        first_publication: Uuid::new_v4(),
        first_parent_is_request: false,
        first_domain_command: "original-domain-child".into(),
        publication_digest: "b".repeat(64),
        first_domain_digest: "c".repeat(64),
        source_digest: source_digest(&source).unwrap(),
    };
    let old_origin = json!({
        "format": origin.format, "epoch": origin.epoch, "identity": origin.identity,
        "kind": origin.kind, "domainId": origin.domain_id,
        "firstPublication": origin.first_publication,
        "firstDomainCommand": origin.first_domain_command,
        "publicationDigest": origin.publication_digest,
        "firstDomainDigest": origin.first_domain_digest,
        "sourceDigest": origin.source_digest
    });
    assert_eq!(
        serde_json::to_vec(&origin).unwrap(),
        serde_json::to_vec(&serde_json::from_value::<DomainOriginRecord>(old_origin).unwrap())
            .unwrap()
    );
    assert!(serde_json::to_value(&origin)
        .unwrap()
        .get("firstParentIsRequest")
        .is_none());
}

#[path = "ordinary_archive_domain_backfill_driver_tests.rs"]
mod driver_tests;

#[test]
fn historical_domain_census_preserves_protected_catalog_and_project_content_ownership() {
    let f = Fixture::new();
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    let census = f.census(&gate);
    assert_eq!(census.records().len(), 1);
    assert_eq!(census.records()[0].versions().len(), 2);
    let c = f.store.lock().unwrap();
    let catalog = inventory::authenticated_latest_projection_in(&c, &index::catalog_key(f.project))
        .unwrap()
        .unwrap();
    assert_eq!(catalog.ownership, protected(f.project).ownership);
    let body =
        inventory::authenticated_latest_projection_in(&c, &census.records()[0].record().key())
            .unwrap()
            .unwrap();
    assert_eq!(
        body.ownership,
        InventoryOwnership::project(f.project.to_string())
    );
    drop(c);
    assert_eq!(f.counts(), before);
}
