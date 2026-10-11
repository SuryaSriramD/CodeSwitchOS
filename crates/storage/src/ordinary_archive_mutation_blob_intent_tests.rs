//! Genuine frozen migration/activation fixture, with only its native classifier stubbed.
use super::*;
#[test]
fn frozen_content_intent_preserves_manifest_original_without_live_digest() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("blockers.db"), &APP_KEY).unwrap();
    let blobs = BlobStore::open(dir.path().join("blobs"), &APP_KEY).unwrap();
    let project = Uuid::new_v4();
    let conversation = Uuid::new_v4();
    let turn = Uuid::new_v4();
    let request = Uuid::new_v4();
    store.commit(SourceNamespace::Journal.key(),0,"activated-historical-source",&json!({"conversations":[{"id":conversation,"projectId":project,"title":"original title","updatedAt":1,"turns":[{"id":turn,"commandId":request,"phase":"completed","prompt":"exact original"}]}]}),&[]).unwrap();
    let mut quarantines = vec![];
    {
        let gate = store.dispatch_guard().unwrap();
        store
            .begin_archive_migration(&gate, &"b".repeat(64), 0)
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
                    body: blobs.put(item.canonical_body().unwrap()).unwrap(),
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
                    body: blobs.put(item.canonical_body().unwrap()).unwrap(),
                    ordinal: *ordinal,
                    closed: *closed,
                })),
                ArchiveMigrationItemKind::ActiveTurn { .. } => {
                    quarantines.push(handle.publication_id());
                    ArchiveMappedBodyItem::Quarantine(ArchiveBodyQuarantine::OwnerEvidenceRequired)
                }
                _ => panic!("unexpected historical fixture item"),
            };
            store
                .publish_archive_body_item(&gate, &blobs, &handle, &mapped)
                .unwrap();
        }
        while !store
            .archive_migration_source_validation_progress(&gate)
            .unwrap()
            .sources_complete
        {
            store
                .step_archive_migration_source_validation(&gate)
                .unwrap();
        }
    }
    let f = Fixture {
        dir,
        store,
        projects: vec![project],
        quarantines,
        request: Some(request),
    };
    f.finish();
    activity(&f);
    let gate = f.store.dispatch_guard().unwrap();
    let (writers, activity) = capture(&f, &gate);
    resolve_owner(&f, &gate, &writers, &activity);
    let ready = ready(&f, &gate, &writers, &activity);
    f.store
        .activate_ordinary_archive(
            &gate,
            &ready,
            &writers,
            Some(&activity),
            &[],
            |_, _, _, _| Ok(()),
        )
        .unwrap();
    let original_before = request_claims::original_request_projection_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        project,
        request,
    )
    .unwrap()
    .unwrap();
    assert!(original_before
        .projection
        .get("publicationDigest")
        .is_none());
    let ArchiveRecordRead::Present(header) = f
        .store
        .read_archive_conversation(&gate, &blobs, project, conversation)
        .unwrap()
    else {
        panic!("missing copied header")
    };
    let ArchiveRecordRead::Present(latest) = f
        .store
        .read_archive_latest_turn(&gate, &blobs, project, conversation)
        .unwrap()
    else {
        panic!("missing exact copied latest turn")
    };
    let closed = latest.turn.unwrap();
    assert!(closed.record.closed);
    let original: ProtectedRequestRecord =
        serde_json::from_value(original_before.projection.clone()).unwrap();
    assert!(matches!(
        original.provenance,
        RequestProvenance::FrozenJournal { .. }
    ));
    assert!(original.publication_digest.is_none());
    let ArchiveRecordRead::Present(active) = f
        .store
        .read_archive_active_turn(&gate, project, conversation)
        .unwrap()
    else {
        panic!("missing resolved active record")
    };
    let bytes = br#"{"title":"expected historical update"}"#;
    let expected = BlobRef {
        hash: hex::encode(Sha256::digest(bytes)),
        size: bytes.len() as u64,
    };
    let mut record = header.record.clone();
    record.body = expected.clone();
    record.catalog.title = "expected historical update".into();
    let changes = [ArchiveRecordChange::Conversation {
        expected_revision: header.revision,
        record,
    }];
    let guards = [
        ProjectionGuard {
            key: header.record.key(),
            expected_revision: header.revision,
        },
        ProjectionGuard {
            key: active.record.key(),
            expected_revision: active.revision,
        },
        ProjectionGuard {
            key: closed.record.key(),
            expected_revision: closed.revision,
        },
    ];
    let lifecycle = ProjectionGuard {
        key: format!("project.lifecycle.v1.{project}"),
        expected_revision: header.lifecycle_revision,
    };
    let publication = Uuid::new_v4();
    let core = Uuid::new_v4();
    // Storage validates the exact original/manifest; these Core observations
    // grant nothing. Actual coordinator wrappers separately own/check Core.
    let mut wrong = original.clone();
    if let RequestProvenance::FrozenJournal {
        manifest_digest, ..
    } = &mut wrong.provenance
    {
        *manifest_digest = "0".repeat(64);
    }
    assert!(f
        .store
        .retain_archive_mutation_blob_intent(
            &gate,
            publication,
            &wrong,
            header.epoch,
            core,
            1,
            &changes,
            &guards,
            &lifecycle
        )
        .is_err());
    f.store
        .retain_archive_mutation_blob_intent(
            &gate,
            publication,
            &original,
            header.epoch,
            core,
            1,
            &changes,
            &guards,
            &lifecycle,
        )
        .unwrap();
    assert!(blobs.get(&expected).is_err());
    let intent_key = format!("ordinary.archive.v1.mutation-blob-intent.{project}.{publication}");
    let intent_command =
        format!("ordinary-archive-mutation-blob-intent:v1:{project}:{publication}");
    let first = f
        .store
        .authenticated_command_projection(&intent_key, &intent_command)
        .unwrap()
        .unwrap();
    assert_eq!(first.projection["original"], original_before.projection);
    // The bounded adapter reads the unchanged native intent recipe and only
    // expected ownership; the physical body is deliberately still absent.
    {
        let c = f.store.lock().unwrap();
        let mut bytes = 0usize;
        let (typed, result) = publication::mutation_blob_intent::read_in_charged(
            &c,
            &APP_KEY,
            &intent_key,
            &intent_command,
            &mut |n| {
                bytes += n;
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(result, first.result);
        assert_eq!(typed.original, original);
        assert_eq!(
            typed.census_expected_blobs().unwrap(),
            vec![expected.clone()]
        );
        let mut remaining = bytes;
        let mut charge = |n| {
            remaining = remaining.checked_sub(n).ok_or(Error::InvalidInput)?;
            Ok(())
        };
        assert!(publication::mutation_blob_intent::read_in_charged(
            &c,
            &APP_KEY,
            &intent_key,
            &intent_command,
            &mut charge
        )
        .unwrap()
        .is_some());
        assert!(publication::mutation_blob_intent::read_in_charged(
            &c,
            &APP_KEY,
            &intent_key,
            &intent_command,
            &mut charge
        )
        .is_err());
        assert!(publication::mutation_blob_intent::read_in_charged(
            &c,
            &[19; 32],
            &intent_key,
            &intent_command,
            &mut |_| Ok(())
        )
        .is_err());
    }
    let pending_census = f.store.observe_archive_domain_origins(&gate, &blobs).unwrap_or_else(|error| {
        let c = f.store.lock().unwrap();
        let counts: (u64, u64, u64) = c.query_row(
            "SELECT (SELECT count(*) FROM commands), (SELECT count(*) FROM commands WHERE projection_key='execution.continuity.head.v1'), (SELECT count(*) FROM commands WHERE projection_key LIKE 'ordinary.archive.v1.blocker-page.%')",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        panic!("frozen mutation pending census refused: {error}; original_count={}, receipt_count={}, blocker_page_count={}", counts.0, counts.1, counts.2)
    });
    assert!(pending_census.blockers().iter().any(|v| matches!(v, ArchiveDomainAccountingBlocker::UnpublishedMutationBlobIntent { publication_id, .. } if *publication_id == publication)));
    assert_eq!(blobs.put(bytes).unwrap(), expected);
    let receipt = f
        .store
        .publish_archive_update(
            &gate,
            &blobs,
            publication,
            request,
            project,
            &changes,
            &guards,
        )
        .unwrap();
    assert!(!receipt.receipt.duplicate);
    let census = f
        .store
        .observe_archive_domain_origins(&gate, &blobs)
        .unwrap();
    // Bounded fixture-only evidence: keep the complete readiness assertion, and
    // identify protected control-family omissions without logging content.
    let control_keys = {
        let c = f.store.lock().unwrap();
        let mut query = c.prepare("SELECT projection_key FROM projections WHERE projection_key >= 'ordinary.archive.v1.' AND projection_key < 'ordinary.archive.v1/' ORDER BY projection_key LIMIT 65").unwrap();
        let keys = query
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        keys.into_iter()
            .filter(|key| {
                census.blockers().iter().any(|blocker| {
                    matches!(blocker,
                ArchiveDomainAccountingBlocker::UnsupportedArchiveRecord { key_digest }
                    if *key_digest == hex::encode(Sha256::digest(key.as_bytes())))
                })
            })
            .take(16)
            .collect::<Vec<_>>()
    };
    assert!(census.blockers().is_empty(),
        "frozen census blockers (first 16 of {}): {:?}; unsupported fixture keys (at most 16): {:?}",
        census.blockers().len(), census.blockers().iter().take(16).collect::<Vec<_>>(), control_keys);

    let after = request_claims::original_request_projection_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        project,
        request,
    )
    .unwrap()
    .unwrap();
    assert_eq!(after.projection, original_before.projection);
    assert_eq!(after.result, original_before.result);
    std::fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", expected.hash)),
    )
    .unwrap();
    assert!(
        f.store
            .publish_archive_update(
                &gate,
                &blobs,
                publication,
                request,
                project,
                &changes,
                &guards
            )
            .unwrap()
            .receipt
            .duplicate
    );
}
