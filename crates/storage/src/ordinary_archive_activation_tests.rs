use super::*;
use crate::{AuthenticatedAnchoredProjection, DirectChatWriterKeyObservation};
// Storage tests mock only the pure native classifier. Production requires the
// independent native CoreSession/owner validator and borrowed broker fence.
pub(super) fn capture(
    f: &Fixture,
    gate: &DispatchGuard<'_>,
) -> (
    DirectChatWriterKeyObservation,
    AuthenticatedAnchoredProjection,
) {
    (
        f.store.observe_direct_chat_writer_keys(gate).unwrap(),
        f.store
            .authenticated_projection_from_latest_primary_with_dispatch(
                gate,
                "project.activity.commit-head.v1",
                "project.activity.registry.v1",
            )
            .unwrap(),
    )
}
fn activity(f: &Fixture) {
    let owner = application();
    f.store
        .commit_with_inventory(
            "project.activity.commit-head.v1",
            0,
            "activation-fixture-empty-native-activity",
            &json!({"registryRevision":1}),
            &[],
            &[ProjectionUpdate {
                key: "project.activity.registry.v1".into(),
                expected_revision: 0,
                value: json!({"nativeActivity":[]}),
            }],
            &[],
            &CommitInventory {
                primary: owner.clone(),
                command: owner.clone(),
                companions: [("project.activity.registry.v1".into(), owner)].into(),
                events: vec![],
            },
        )
        .unwrap();
}
fn ready(
    f: &Fixture,
    gate: &DispatchGuard<'_>,
    writers: &DirectChatWriterKeyObservation,
    activity: &AuthenticatedAnchoredProjection,
) -> ArchiveActivationReadiness {
    let mut scan = f
        .store
        .begin_archive_activation_scan(gate, writers, Some(activity))
        .unwrap();
    loop {
        let page = f
            .store
            .step_archive_activation_scan(gate, &mut scan)
            .unwrap();
        assert!(page.stale_original_quarantines.is_empty());
        if page.complete {
            break;
        }
    }
    f.store
        .finish_archive_activation_scan(gate, scan, writers, Some(activity))
        .unwrap()
}
pub(super) fn activate(f: &Fixture) -> ArchiveNativeSession {
    activity(f);
    let gate = f.store.dispatch_guard().unwrap();
    let (writers, activity) = capture(f, &gate);
    let ready = ready(f, &gate, &writers, &activity);
    f.store
        .activate_ordinary_archive(
            &gate,
            &ready,
            &writers,
            Some(&activity),
            &[],
            |_, _, _, _| Ok(()),
        )
        .unwrap()
}
pub(super) fn request(
    f: &Fixture,
    native: &ArchiveNativeSession,
    gate: &DispatchGuard<'_>,
) -> (
    BlobStore,
    ArchiveNewRequestIntent,
    RequestClaimSpec,
    ProtectedRequestRecord,
    Vec<ArchiveRecordChange>,
) {
    let blobs = BlobStore::open(f.dir.path().join("blobs"), &APP_KEY).unwrap();
    let project = Uuid::new_v4();
    let turn = Uuid::new_v4();
    let intent = f
        .store
        .mint_native_archive_conversation_request(gate, native, project, turn)
        .unwrap();
    let conversation = intent.conversation_id();
    let identity = RequestIdentity {
        request_id: intent.request_id(),
        project_id: project,
        conversation_id: conversation,
        turn_id: turn,
        descriptor_digest: "c".repeat(64),
    };
    let spec = RequestClaimSpec {
        epoch: native.epoch(),
        expected_root_revision: request_claims::historical_root_state(
            &f.store.lock().unwrap(),
            &APP_KEY,
        )
        .unwrap()
        .unwrap()
        .1,
        request_id: identity.request_id,
        project_id: project,
        conversation_id: conversation,
        turn_id: turn,
        descriptor_digest: identity.descriptor_digest.clone(),
        lifecycle_guard: ProjectionGuard {
            key: format!("project.lifecycle.v1.{project}"),
            expected_revision: 0,
        },
    };
    let request = ProtectedRequestRecord {
        format: FORMAT,
        identity: identity.clone(),
        provenance: RequestProvenance::Live,
        publication_digest: None,
    };
    let changes = vec![
        ArchiveRecordChange::Conversation {
            expected_revision: 0,
            record: IndexedConversationRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: project,
                conversation_id: conversation,
                body: blobs.put(b"{}").unwrap(),
                catalog: CatalogMetadata {
                    title: "New native request".into(),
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
                body: blobs.put(br#"{"prompt":"new original"}"#).unwrap(),
                ordinal: 1,
                closed: false,
            },
        },
        ArchiveRecordChange::ActiveTurn {
            expected_revision: 0,
            record: ActiveTurnRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: project,
                conversation_id: conversation,
                identity: Some(identity),
            },
        },
    ];
    (blobs, intent, spec, request, changes)
}
#[test]
fn activation_scans_all_authenticated_pages_and_refuses_partial_or_missing_original() {
    let f = Fixture::new(35, false);
    f.finish();
    activity(&f);
    let gate = f.store.dispatch_guard().unwrap();
    let (writers, activity) = capture(&f, &gate);
    let scan = f
        .store
        .begin_archive_activation_scan(&gate, &writers, Some(&activity))
        .unwrap();
    assert!(f
        .store
        .finish_archive_activation_scan(&gate, scan, &writers, Some(&activity))
        .is_err());
    let mut scan = f
        .store
        .begin_archive_activation_scan(&gate, &writers, Some(&activity))
        .unwrap();
    let mut count = 0;
    loop {
        let page = f
            .store
            .step_archive_activation_scan(&gate, &mut scan)
            .unwrap();
        assert!(page.inspected <= 8);
        count += page.inspected;
        if page.complete {
            break;
        }
    }
    assert_eq!(count, 35);
    f.store
        .finish_archive_activation_scan(&gate, scan, &writers, Some(&activity))
        .unwrap();
    let mut scan = f
        .store
        .begin_archive_activation_scan(&gate, &writers, Some(&activity))
        .unwrap();
    {
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute(
            "DELETE FROM commands WHERE command_id=?1",
            [f.quarantines[0].to_string()],
        )
        .unwrap();
    }
    let mut failed = false;
    for _ in 0..5 {
        match f.store.step_archive_activation_scan(&gate, &mut scan) {
            Err(_) => {
                failed = true;
                break;
            }
            Ok(page) => {
                if page.complete {
                    break;
                }
            }
        }
    }
    assert!(failed);
}
#[test]
fn activation_requires_real_native_callback_and_authenticates_scoped_missing_active_separately() {
    let f = Fixture::new(1, false);
    f.finish();
    activity(&f);
    let gate = f.store.dispatch_guard().unwrap();
    let (writers, activity) = capture(&f, &gate);
    let ready = ready(&f, &gate, &writers, &activity);
    let project = f.projects[0];
    let conversation = Uuid::new_v4();
    let queries = [ArchiveActivationOwnerQuery {
        project_id: project,
        conversation_id: conversation,
    }];
    assert!(f
        .store
        .activate_ordinary_archive(
            &gate,
            &ready,
            &writers,
            Some(&activity),
            &queries,
            |_, _, _, coverage| {
                let entry = coverage.conversation(project, conversation).unwrap();
                assert!(entry.is_blocked());
                assert!(entry.active_record().is_none());
                Err(Error::InvalidInput)
            }
        )
        .is_err());
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
    let session = f
        .store
        .activate_ordinary_archive(
            &gate,
            &ready,
            &writers,
            Some(&activity),
            &queries,
            |_, _, _, _| Ok(()),
        )
        .unwrap();
    assert!(f
        .store
        .mint_native_archive_request(&gate, &session, project, conversation, Uuid::new_v4())
        .is_err());
    let unrelated = Uuid::new_v4();
    assert!(f
        .store
        .mint_native_archive_request(&gate, &session, unrelated, conversation, Uuid::new_v4())
        .is_ok());
}
#[test]
fn empty_native_activity_without_proof_does_not_certify_an_empty_installation() {
    let f = Fixture::new(0, false);
    f.finish();
    let gate = f.store.dispatch_guard().unwrap();
    let writers = f.store.observe_direct_chat_writer_keys(&gate).unwrap();
    let mut scan = f
        .store
        .begin_archive_activation_scan(&gate, &writers, None)
        .unwrap();
    assert!(
        f.store
            .step_archive_activation_scan(&gate, &mut scan)
            .unwrap()
            .complete
    );
    assert!(f
        .store
        .finish_archive_activation_scan(&gate, scan, &writers, None)
        .is_err());
}
#[test]
fn activated_fresh_requires_native_intent_and_live_root_advancement_preserves_blocker_proofs() {
    let f = Fixture::new(1, false);
    f.finish();
    let session = activate(&f);
    let gate = f.store.dispatch_guard().unwrap();
    let (blobs, intent, spec, record, changes) = request(&f, &session, &gate);
    assert!(f
        .store
        .publish_fresh_archive_request(&gate, &blobs, &spec, &record, &changes, &[])
        .is_err());
    assert!(matches!(
        f.store
            .publish_prepared_archive_request(&gate, &blobs, intent, &spec, &record, &changes, &[])
            .unwrap(),
        RequestClaimCommit::Fresh { .. }
    ));
    assert!(f
        .store
        .read_archive_scoped_blockers(
            &gate,
            ArchiveBlockerQuery::ProjectCleanup {
                project_id: f.projects[0]
            }
        )
        .unwrap()
        .is_blocked());
    assert!(!f
        .store
        .read_archive_scoped_blockers(
            &gate,
            ArchiveBlockerQuery::ProjectCleanup {
                project_id: spec.project_id
            }
        )
        .unwrap()
        .is_blocked());
    assert!(matches!(
        f.store
            .publish_fresh_archive_request(&gate, &blobs, &spec, &record, &changes, &[])
            .unwrap(),
        RequestClaimCommit::Existing { .. }
    ));
    assert!(matches!(
        f.store
            .read_archive_conversation(&gate, &blobs, spec.project_id, spec.conversation_id)
            .unwrap(),
        ArchiveRecordRead::Present(_)
    ));
}
#[test]
fn activation_faults_rollback_or_resume_original_without_second_native_callback() {
    use observation::CommitBoundary::*;
    for boundary in [
        TransactionOpened,
        EventStaged,
        EventsStaged,
        ProjectionStaged,
        BeforeCommit,
        Committed,
    ] {
        let f = Fixture::new(0, false);
        f.finish();
        activity(&f);
        let gate = f.store.dispatch_guard().unwrap();
        let (writers, activity) = capture(&f, &gate);
        let ready = ready(&f, &gate, &writers, &activity);
        assert!(f
            .store
            .activate_ordinary_archive_observed(
                &gate,
                &ready,
                &writers,
                Some(&activity),
                &[],
                |_, _, _, _| Ok(()),
                |seen| if seen == boundary {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            )
            .is_err());
        if boundary != Committed {
            assert!(publication::activation(&f.store.lock().unwrap()).is_err());
        }
        let session = f
            .store
            .activate_ordinary_archive(
                &gate,
                &ready,
                &writers,
                Some(&activity),
                &[],
                |_, _, _, _| {
                    assert_ne!(boundary, Committed);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(session.activation_id(), ready.publication_id());
    }
}
#[test]
fn reopen_rejects_previous_process_session_and_minted_intent() {
    let f = Fixture::new(0, false);
    f.finish();
    let session = activate(&f);
    let (blobs, intent, spec, record, changes) = {
        let gate = f.store.dispatch_guard().unwrap();
        request(&f, &session, &gate)
    };
    let path = f.dir.path().join("blockers.db");
    drop(f.store);
    let store = Store::open(path, &APP_KEY).unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .mint_native_archive_request(
            &gate,
            &session,
            spec.project_id,
            spec.conversation_id,
            spec.turn_id
        )
        .is_err());
    assert!(store
        .publish_prepared_archive_request(&gate, &blobs, intent, &spec, &record, &changes, &[])
        .is_err());
    let new = store.open_archive_native_session(&gate, || Ok(())).unwrap();
    let new_intent = store
        .mint_native_archive_request(
            &gate,
            &new,
            spec.project_id,
            spec.conversation_id,
            spec.turn_id,
        )
        .unwrap();
    assert_ne!(new_intent.request_id(), spec.request_id);
}
fn resolve_owner(
    f: &Fixture,
    gate: &DispatchGuard<'_>,
    writers: &DirectChatWriterKeyObservation,
    activity: &AuthenticatedAnchoredProjection,
) -> Uuid {
    let id = {
        let c = f.store.lock().unwrap();
        *f.quarantines
            .iter()
            .find(|id| {
                original(&c, &APP_KEY, **id).unwrap().unwrap().1.quarantine
                    == Some(ArchiveBodyQuarantine::OwnerEvidenceRequired)
            })
            .unwrap()
    };
    let mut scan = f
        .store
        .begin_archive_conversation_coverage(gate, id)
        .unwrap();
    while let Some(page) = f
        .store
        .prepare_archive_conversation_coverage_page(gate, &scan)
        .unwrap()
    {
        f.store
            .advance_archive_conversation_coverage(gate, &mut scan, &page)
            .unwrap();
    }
    let coverage = f
        .store
        .finish_archive_conversation_coverage(gate, scan)
        .unwrap();
    let intent = f
        .store
        .prepare_archive_ownership_resolution(gate, &coverage, writers, Some(activity))
        .unwrap();
    f.store
        .resolve_archive_owner_quarantine(
            gate,
            &intent,
            &coverage,
            writers,
            Some(activity),
            |_, _, _| Ok(ArchiveOwnershipDecision::Settled),
        )
        .unwrap();
    id
}
#[test]
fn stale_native_digest_is_reported_as_original_quarantine_and_never_certifies_cutover() {
    let f = Fixture::new(0, true);
    f.finish();
    activity(&f);
    let gate = f.store.dispatch_guard().unwrap();
    let (writers, old) = capture(&f, &gate);
    let id = resolve_owner(&f, &gate, &writers, &old);
    let owner = application();
    f.store
        .commit_with_inventory_with_dispatch(
            &gate,
            "project.activity.commit-head.v1",
            1,
            "activation-fixture-native-change",
            &json!({"registryRevision":2}),
            &[],
            &[ProjectionUpdate {
                key: "project.activity.registry.v1".into(),
                expected_revision: 1,
                value: json!({"nativeActivity":[],"changed":true}),
            }],
            &[],
            &CommitInventory {
                primary: owner.clone(),
                command: owner.clone(),
                companions: [("project.activity.registry.v1".into(), owner)].into(),
                events: vec![],
            },
        )
        .unwrap();
    let (writers, current) = capture(&f, &gate);
    let mut scan = f
        .store
        .begin_archive_activation_scan(&gate, &writers, Some(&current))
        .unwrap();
    let mut stale = vec![];
    loop {
        let page = f
            .store
            .step_archive_activation_scan(&gate, &mut scan)
            .unwrap();
        stale.extend(page.stale_original_quarantines);
        if page.complete {
            break;
        }
    }
    assert_eq!(stale, vec![id]);
    assert!(f
        .store
        .finish_archive_activation_scan(&gate, scan, &writers, Some(&current))
        .is_err());
    resolve_owner(&f, &gate, &writers, &current);
    ready(&f, &gate, &writers, &current);
}
#[test]
fn missing_activation_survivor_is_not_a_return_to_unactivated_migration() {
    let f = Fixture::new(0, false);
    f.finish();
    let session = activate(&f);
    let gate = f.store.dispatch_guard().unwrap();
    {
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        let command = format!("archive-activation:{}", session.activation_id());
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [publication::ACTIVATION_KEY],
        )
        .unwrap();
        c.execute("DELETE FROM data_inventory_records WHERE (record_kind='projection' AND record_id=?1) OR (record_kind='command' AND record_id=?2)",params![publication::ACTIVATION_KEY,command]).unwrap();
        c.execute(
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            [&command],
        )
        .unwrap();
        c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
            .unwrap();
    }
    assert!(matches!(
        publication::activation(&f.store.lock().unwrap()),
        Err(Error::IntegrityFailed)
    ));
    assert!(f
        .store
        .open_archive_native_session(&gate, || Ok(()))
        .is_err());
    let (writers, activity) = capture(&f, &gate);
    assert!(f
        .store
        .begin_archive_activation_scan(&gate, &writers, Some(&activity))
        .is_err());
}
#[test]
fn older_snapshot_omission_cannot_make_an_original_renderer_uuid_fresh() {
    let f = Fixture::new(0, false);
    f.finish();
    let session = activate(&f);
    let gate = f.store.dispatch_guard().unwrap();
    let restored_path = f.dir.path().join("older-snapshot.db");
    {
        let c = f.store.lock().unwrap();
        let busy: i64 = c
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
            .unwrap();
        assert_eq!(busy, 0);
        std::fs::copy(f.dir.path().join("blockers.db"), &restored_path).unwrap();
    }
    let (blobs, intent, spec, record, changes) = request(&f, &session, &gate);
    f.store
        .publish_prepared_archive_request(&gate, &blobs, intent, &spec, &record, &changes, &[])
        .unwrap();
    let restored = Store::open(restored_path, &APP_KEY).unwrap();
    let restored_gate = restored.dispatch_guard().unwrap();
    assert!(matches!(
        restored
            .inspect_request_claim(spec.project_id, spec.request_id)
            .unwrap(),
        RequestClaimInspection::UnusedAtRoot { .. }
    ));
    assert!(restored
        .publish_fresh_archive_request(&restored_gate, &blobs, &spec, &record, &changes, &[])
        .is_err());
    assert!(restored
        .mint_native_archive_request(
            &restored_gate,
            &session,
            spec.project_id,
            spec.conversation_id,
            spec.turn_id
        )
        .is_err());
    let current = restored
        .open_archive_native_session(&restored_gate, || Ok(()))
        .unwrap();
    let new = restored
        .mint_native_archive_request(
            &restored_gate,
            &current,
            spec.project_id,
            spec.conversation_id,
            spec.turn_id,
        )
        .unwrap();
    assert_ne!(new.request_id(), spec.request_id);
    assert!(matches!(
        restored
            .inspect_request_claim(spec.project_id, spec.request_id)
            .unwrap(),
        RequestClaimInspection::UnusedAtRoot { .. }
    ));
}
#[test]
fn project_deletion_between_native_mint_and_publish_refuses_fresh() {
    let f = Fixture::new(0, false);
    f.finish();
    let session = activate(&f);
    let gate = f.store.dispatch_guard().unwrap();
    let (blobs, intent, spec, record, changes) = request(&f, &session, &gate);
    f.store.commit_with_inventory_with_dispatch(&gate,&spec.lifecycle_guard.key,0,"activation-deleting-project",&json!({"schema_version":1,"project_id":spec.project_id,"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&spec.project_id.to_string(),0)).unwrap();
    assert!(f
        .store
        .publish_prepared_archive_request(&gate, &blobs, intent, &spec, &record, &changes, &[])
        .is_err());
    assert!(matches!(
        f.store
            .inspect_request_claim(spec.project_id, spec.request_id)
            .unwrap(),
        RequestClaimInspection::UnusedAtRoot { .. }
    ));
}
#[test]
fn activated_quarantine_still_blocks_cleanup_even_with_authenticated_deleting_state() {
    let f = Fixture::new(0, true);
    f.finish();
    activity(&f);
    {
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
    }
    let project = f.projects[0];
    f.store
        .commit_with_inventory(
            &format!("project.lifecycle.v1.{project}"),
            0,
            "activation-delete-blocked-project",
            &json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&project.to_string(), 0),
        )
        .unwrap();
    assert!(matches!(
        f.store
            .tombstone_ordinary_archive_request(project, f.request.unwrap()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}

#[test]
fn activation_observation_proves_inactive_then_preserves_frozen_outbox_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("blockers.db"), &APP_KEY).unwrap();
    let blobs = BlobStore::open(dir.path().join("blobs"), &APP_KEY).unwrap();
    {
        let gate = store.dispatch_guard().unwrap();
        assert!(store
            .read_archive_activation_with_dispatch(&gate)
            .unwrap()
            .is_none());
    }
    let project = Uuid::new_v4();
    for revision in 1..=2 {
        let owner = application();
        store.commit_with_inventory(SourceNamespace::OutboxStages.key(),revision-1,&format!("activation-stage-{revision}"),&json!({"format":1,"identity":{"projectId":project,"conversationId":Uuid::new_v4(),"turnId":Uuid::new_v4(),"originatingRequestId":Uuid::new_v4()}}),&[],&[],&[],&CommitInventory{primary:owner.clone(),command:owner,companions:Default::default(),events:vec![]}).unwrap();
    }
    {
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
            store
                .publish_archive_body_item(
                    &gate,
                    &blobs,
                    &handle,
                    &ArchiveMappedBodyItem::EmptySource,
                )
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
        assert!(store
            .read_archive_activation_with_dispatch(&gate)
            .unwrap()
            .is_none());
    }
    let f = Fixture {
        dir,
        store,
        projects: vec![],
        quarantines: vec![],
        request: None,
    };
    f.finish();
    let session = activate(&f);
    let gate = f.store.dispatch_guard().unwrap();
    let value = f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .unwrap();
    assert_eq!(value.epoch(), session.epoch());
    assert_eq!(value.activation_id(), session.activation_id());
    assert_eq!(value.frozen_outbox_through_revision(), 2);
    assert!(matches!(
        f.store.commit_with_updates_with_dispatch(
            &gate,
            SourceNamespace::OutboxStages.key(),
            2,
            "after-freeze-stage",
            &json!({}),
            &[],
            &[],
            &[]
        ),
        Err(Error::LegacyArchiveSourceFrozen)
    ));
}
#[test]
fn activation_format_fence_rejects_unproven_upgrade_and_retained_activation_downgrade() {
    for activated in [false, true] {
        let f = Fixture::new(0, false);
        f.finish();
        if activated {
            activate(&f);
        }
        let c = f.store.lock().unwrap();
        c.execute(
            "UPDATE storage_format_versions SET version=?1 WHERE format='direct_chat_journal'",
            [if activated {
                DIRECT_CHAT_JOURNAL_DEFAULT_FORMAT
            } else {
                DIRECT_CHAT_JOURNAL_ACTIVATED_FORMAT
            }],
        )
        .unwrap();
        assert!(crate::verify_schema(&c, &APP_KEY).is_err());
        drop(c);
        let path = f.dir.path().join("blockers.db");
        drop(f.store);
        assert!(Store::open(&path, &APP_KEY).is_err());
        assert!(Store::restore_from(&path, f.dir.path().join("refused.db"), &APP_KEY).is_err());
    }
}
#[test]
fn activated_backup_reopens_only_with_original_activation_authority() {
    let f = Fixture::new(0, false);
    f.finish();
    let session = activate(&f);
    let backup = f.dir.path().join("activation-backup.db");
    f.store.backup_to(&backup).unwrap();
    let restored = Store::restore_from(
        &backup,
        f.dir.path().join("activation-restored.db"),
        &APP_KEY,
    )
    .unwrap();
    let gate = restored.dispatch_guard().unwrap();
    let value = restored
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .unwrap();
    assert_eq!(value.activation_id(), session.activation_id());
    assert!(restored
        .mint_native_archive_request(
            &gate,
            &session,
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4()
        )
        .is_err());
    drop(gate);
    let c = restored.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute(
        "DELETE FROM commands WHERE command_id=?1",
        [format!("archive-activation:{}", session.activation_id())],
    )
    .unwrap();
    assert!(crate::verify_schema(&c, &APP_KEY).is_err());
}

#[test]
fn downgraded_format_and_lost_activation_family_cannot_hide_retained_body_authority() {
    let f = Fixture::new(0, false);
    f.finish();
    let session = activate(&f);
    {
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        let command = format!("archive-activation:{}", session.activation_id());
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [publication::ACTIVATION_KEY],
        )
        .unwrap();
        c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
            .unwrap();
        c.execute(
            "DELETE FROM data_inventory_records WHERE record_id IN (?1,?2)",
            params![publication::ACTIVATION_KEY, &command],
        )
        .unwrap();
        c.execute(
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            [&command],
        )
        .unwrap();
        c.execute(
            "UPDATE storage_format_versions SET version=?1 WHERE format='direct_chat_journal'",
            [DIRECT_CHAT_JOURNAL_DEFAULT_FORMAT],
        )
        .unwrap();
        assert!(original(&c, &APP_KEY, session.activation_id())
            .unwrap()
            .is_some());
        assert!(crate::verify_schema(&c, &APP_KEY).is_err());
    }
    let path = f.dir.path().join("blockers.db");
    drop(f.store);
    assert!(Store::open(&path, &APP_KEY).is_err());
}

#[test]
fn activated_historical_header_update_preserves_first_request_and_closed_body_bytes() {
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
    let mut body: Value = serde_json::from_slice(&header.body).unwrap();
    body["title"] = json!("updated title");
    let mut record = header.record;
    record.body = blobs.put(&serde_json::to_vec(&body).unwrap()).unwrap();
    record.catalog.title = "updated title".into();
    let publication = Uuid::new_v4();
    let changes = [ArchiveRecordChange::Conversation {
        expected_revision: header.revision,
        record,
    }];
    let receipt = f
        .store
        .publish_archive_update(&gate, &blobs, publication, request, project, &changes, &[])
        .unwrap();
    assert!(!receipt.receipt.duplicate);
    assert!(
        f.store
            .publish_archive_update(&gate, &blobs, publication, request, project, &changes, &[])
            .unwrap()
            .receipt
            .duplicate
    );
    let original_after = request_claims::original_request_projection_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        project,
        request,
    )
    .unwrap()
    .unwrap();
    assert_eq!(original_before.projection, original_after.projection);
    assert_eq!(original_before.result, original_after.result);
    let ArchiveRecordRead::Present(header) = f
        .store
        .read_archive_conversation(&gate, &blobs, project, conversation)
        .unwrap()
    else {
        panic!("updated header is not readable")
    };
    assert_eq!(header.record.catalog.title, "updated title");
    let ArchiveRecordRead::Present(latest) = f
        .store
        .read_archive_latest_turn(&gate, &blobs, project, conversation)
        .unwrap()
    else {
        panic!("closed original lost")
    };
    let retained = latest.turn.unwrap();
    assert_eq!(retained.body, closed.body);
    assert_eq!(retained.record, closed.record);
    assert_eq!(retained.revision, closed.revision);
}

#[path = "ordinary_archive_mutation_blob_intent_tests.rs"]
mod mutation_blob_intent_tests;

#[path = "ordinary_archive_blocker_controls_tests.rs"]
mod blocker_control_tests;

#[path = "ordinary_archive_postactivation_accounting_tests.rs"]
mod postactivation_accounting_tests;
