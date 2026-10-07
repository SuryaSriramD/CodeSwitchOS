use super::*;
use serde_json::json;
const APP_KEY: [u8; 32] = [153; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    project: Uuid,
    conversation: Uuid,
    requests: Vec<(Uuid, Uuid)>,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("migration.db"), &APP_KEY).unwrap();
        Self {
            dir,
            store,
            project: Uuid::new_v4(),
            conversation: Uuid::new_v4(),
            requests: (0..3).map(|_| (Uuid::new_v4(), Uuid::new_v4())).collect(),
        }
    }
    fn journal(&self, revision: u64, items: &[usize]) -> Value {
        let value = json!({"conversations":[{"id":self.conversation,"projectId":self.project,"title":"private title","turns":items.iter().map(|index|json!({"id":self.requests[*index].0,"commandId":self.requests[*index].1,"prompt":"private prompt"})).collect::<Vec<_>>()}]});
        self.store
            .commit(
                SourceNamespace::Journal.key(),
                revision - 1,
                &format!("direct-chat-journal:{revision}"),
                &value,
                &[],
            )
            .unwrap();
        value
    }
    fn stage(&self, revision: u64, item: usize) {
        let value = json!({"format":1,"commandId":Uuid::new_v4(),"identity":{"projectId":self.project,"conversationId":self.conversation,"turnId":self.requests[item].0,"originatingRequestId":self.requests[item].1},"inputDigest":"a".repeat(64),"descriptorDigest":"b".repeat(64),"eventIds":[]});
        let owner = application();
        self.store
            .commit_with_inventory(
                SourceNamespace::OutboxStages.key(),
                revision - 1,
                &format!("stage-{revision}"),
                &value,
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
    }
    fn begin(&self) -> ArchiveMigrationFreeze {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .begin_archive_migration(&gate, &"a".repeat(64), 0)
            .unwrap()
    }
    fn step(&self) -> Result<ArchiveIdentityMigrationProgress> {
        let gate = self.store.dispatch_guard()?;
        self.store.step_archive_migration_identities(&gate)
    }
    fn progress(&self) -> Result<ArchiveIdentityMigrationProgress> {
        let gate = self.store.dispatch_guard()?;
        self.store.archive_identity_migration_progress(&gate)
    }
}
#[test]
fn freeze_is_idempotent_reopens_and_grants_no_activation() {
    let f = Fixture::new();
    f.journal(1, &[0]);
    let frozen = f.begin();
    assert_eq!(f.begin(), frozen);
    assert_eq!(
        frozen.manifest.restore_policy,
        RestorePolicy::HistoricalOnlyUntilNativeFreshness
    );
    assert_eq!(
        frozen.journal_original.as_ref().unwrap().authority,
        ArchiveSourceAuthority::ObservedLegacyReceipt
    );
    assert!(frozen.outbox_original.is_none());
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store.begin_archive_migration(&gate, &"b".repeat(64), 0),
        Err(Error::IdempotencyConflict)
    ));
    drop(gate);
    let reopened = Store::open(f.dir.path().join("migration.db"), &APP_KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert_eq!(
        reopened.read_archive_migration_freeze(&gate).unwrap(),
        Some(frozen)
    );
    assert!(
        !reopened
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
    );
    assert!(matches!(
        publication::activation(&reopened.lock().unwrap()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
#[test]
fn frozen_sources_must_not_advance_disappear_or_roll_back() {
    for mode in 0..3 {
        let f = Fixture::new();
        f.journal(1, &[0]);
        let first = f
            .store
            .load_projection(SourceNamespace::Journal.key())
            .unwrap()
            .unwrap();
        f.journal(2, &[0, 1]);
        f.begin();
        match mode {
            0 => {
                f.store
                    .lock()
                    .unwrap()
                    .execute(
                        "UPDATE projections SET revision=3 WHERE projection_key=?1",
                        [SourceNamespace::Journal.key()],
                    )
                    .unwrap();
            }
            1 => {
                let c = f.store.lock().unwrap();
                c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [SourceNamespace::Journal.key()],
                )
                .unwrap();
            }
            _ => {
                let c = f.store.lock().unwrap();
                c.execute(
                    "UPDATE projections SET revision=1,value_json=?1 WHERE projection_key=?2",
                    params![
                        serde_json::to_string(&first.value).unwrap(),
                        SourceNamespace::Journal.key()
                    ],
                )
                .unwrap();
            }
        }
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f.store.read_archive_migration_freeze(&gate).is_err());
        assert!(f.store.step_archive_migration_identities(&gate).is_err());
    }
}
#[test]
fn identity_pass_visits_all_versions_then_orphans_without_reusing_generic_receipts() {
    let f = Fixture::new();
    let raw = f.requests[0].1.to_string();
    let generic = json!({"originalGeneric":"retained"});
    f.store
        .commit("unrelated-original", 0, &raw, &generic, &[])
        .unwrap();
    f.journal(1, &[0]);
    f.journal(2, &[0, 1]);
    f.journal(3, &[1]);
    f.stage(1, 0);
    f.stage(2, 2);
    f.begin();
    let mut progress = f.progress().unwrap();
    for _ in 0..10 {
        if progress.identity_scan_complete {
            break;
        }
        progress = f.step().unwrap();
    }
    assert!(progress.identity_scan_complete);
    assert_eq!(
        (
            progress.journal_after_revision,
            progress.outbox_after_revision
        ),
        (3, 2)
    );
    assert_eq!(progress.visited_identities, 6);
    assert_eq!(progress.newly_reserved_identities, 3);
    assert_eq!(progress.observed_sources, 5);
    assert_eq!(f.step().unwrap(), progress);
    for (_, request) in &f.requests {
        assert!(matches!(
            f.store.inspect_request_claim(f.project, *request).unwrap(),
            RequestClaimInspection::Occupied { .. }
        ));
    }
    {
        let c = f.store.lock().unwrap();
        let original: Value = serde_json::from_str(
            &c.query_row(
                "SELECT projection_json FROM commands WHERE command_id=?1",
                [&raw],
                |r| r.get::<_, String>(0),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(original, generic);
        let accepted = metadata_in(&c, &APP_KEY, f.project, f.requests[0].1)
            .unwrap()
            .unwrap();
        assert!(matches!(
            accepted.provenance,
            RequestProvenance::FrozenJournal {
                source_revision: 1,
                ..
            }
        ));
        assert!(accepted.publication_digest.is_none());
        let orphan = metadata_in(&c, &APP_KEY, f.project, f.requests[2].1)
            .unwrap()
            .unwrap();
        assert!(matches!(
            orphan.provenance,
            RequestProvenance::RetainedInput {
                stage_revision: 2,
                ..
            }
        ));
        assert!(publication::activation(&c).is_err());
        let checkpoint: String = c
            .query_row(
                "SELECT value_json FROM projections WHERE projection_key=?1",
                [KEY],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!checkpoint.contains("private prompt"));
        assert!(!checkpoint.contains("private title"));
    }
    let blobs = BlobStore::open(f.dir.path().join("blobs"), &APP_KEY).unwrap();
    assert!(matches!(
        f.store
            .read_ordinary_archive_request(&blobs, f.project, f.requests[0].1)
            .unwrap(),
        ExactRequestRead::RecoveryRequired {
            reason: RecoveryReason::ContentUnavailable
        }
    ));
    assert!(matches!(
        f.store
            .read_ordinary_archive_request(&blobs, f.project, f.requests[2].1)
            .unwrap(),
        ExactRequestRead::RecoveryRequired {
            reason: RecoveryReason::RetainedInputNotAccepted
        }
    ));
    let reopened = Store::open(f.dir.path().join("migration.db"), &APP_KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert_eq!(
        reopened.archive_identity_migration_progress(&gate).unwrap(),
        progress
    );
}
#[test]
fn identity_step_faults_roll_back_every_claim_and_checkpoint_and_lost_ack_stays_historical() {
    use observation::CommitBoundary::*;
    for point in [
        TransactionOpened,
        EventStaged,
        EventsStaged,
        ProjectionStaged,
        BeforeCommit,
        Committed,
    ] {
        let f = Fixture::new();
        f.journal(1, &[0]);
        f.begin();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(matches!(
            f.store
                .step_archive_migration_identities_observed(&gate, |boundary| {
                    if boundary == point {
                        Err(Error::InvalidInput)
                    } else {
                        Ok(())
                    }
                }),
            Err(Error::InvalidInput)
        ));
        let progress = f.store.archive_identity_migration_progress(&gate).unwrap();
        if point == Committed {
            assert!(progress.identity_scan_complete);
            assert_eq!(progress.newly_reserved_identities, 1);
            assert_eq!(
                f.store.step_archive_migration_identities(&gate).unwrap(),
                progress
            );
        } else {
            assert_eq!(progress.newly_reserved_identities, 0);
            assert!(!progress.identity_scan_complete);
            assert!(matches!(
                f.store
                    .inspect_request_claim(f.project, f.requests[0].1)
                    .unwrap(),
                RequestClaimInspection::UnusedAtRoot { revision: 1, .. }
            ));
            assert!(
                f.store
                    .step_archive_migration_identities(&gate)
                    .unwrap()
                    .identity_scan_complete
            );
        }
        assert!(matches!(
            f.store
                .inspect_request_claim(f.project, f.requests[0].1)
                .unwrap(),
            RequestClaimInspection::Occupied { .. }
        ));
    }
}
#[test]
fn partial_identity_source_cannot_change_and_missing_source_revisions_never_skip() {
    let f = Fixture::new();
    f.journal(1, &[0, 1]);
    f.journal(2, &[0, 1, 2]);
    f.begin();
    let first = f.step().unwrap();
    assert_eq!(first.next_identity, 1);
    assert_eq!(first.source.as_ref().unwrap().revision, 1);
    f.store.lock().unwrap().execute("UPDATE commands SET projection_json=replace(projection_json,'private prompt','changed prompt') WHERE command_id='direct-chat-journal:1'",[]).unwrap();
    assert!(matches!(f.step(), Err(Error::IntegrityFailed)));
    assert_eq!(f.progress().unwrap(), first);
    let missing = Fixture::new();
    missing.journal(1, &[0]);
    missing.journal(2, &[0, 1]);
    missing.begin();
    {
        let c = missing.store.lock().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        c.execute(
            "DELETE FROM commands WHERE command_id='direct-chat-journal:1'",
            [],
        )
        .unwrap();
    }
    assert!(matches!(missing.step(), Err(Error::IntegrityFailed)));
    assert_eq!(missing.progress().unwrap().visited_identities, 0);
}
#[test]
fn removed_identity_checkpoint_cannot_restart_when_claim_root_survives() {
    let f = Fixture::new();
    f.journal(1, &[0, 1]);
    f.begin();
    f.step().unwrap();
    {
        let c = f.store.lock().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        c.execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id IN (SELECT command_id FROM commands WHERE projection_key=?1)",[KEY]).unwrap();
        c.execute(
            "DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
            [KEY],
        )
        .unwrap();
        c.execute("DELETE FROM commands WHERE projection_key=?1", [KEY])
            .unwrap();
        c.execute("DELETE FROM projections WHERE projection_key=?1", [KEY])
            .unwrap();
    }
    assert!(matches!(f.progress(), Err(Error::IntegrityFailed)));
    assert!(matches!(f.step(), Err(Error::IntegrityFailed)));
    assert!(matches!(
        f.store
            .inspect_request_claim(f.project, f.requests[0].1)
            .unwrap(),
        RequestClaimInspection::Occupied { .. }
    ));
}
#[test]
fn conflicting_reused_uuid_and_unknown_owner_block_identity_coverage() {
    let f = Fixture::new();
    f.journal(1, &[0]);
    let conflicting = json!({"conversations":[{"id":f.conversation,"projectId":f.project,"turns":[{"id":f.requests[1].0,"commandId":f.requests[0].1}]}]});
    f.store
        .commit(
            SourceNamespace::Journal.key(),
            1,
            "direct-chat-journal:2",
            &conflicting,
            &[],
        )
        .unwrap();
    f.begin();
    f.step().unwrap();
    assert!(matches!(f.step(), Err(Error::IdempotencyConflict)));
    assert!(!f.progress().unwrap().identity_scan_complete);
    let unknown = Fixture::new();
    unknown.store.commit(SourceNamespace::Journal.key(),0,"unknown-owner",&json!({"conversations":[{"id":unknown.conversation,"projectId":"unknown","turns":[]}]}),&[]).unwrap();
    unknown.begin();
    assert!(matches!(unknown.step(), Err(Error::IntegrityFailed)));
    assert_eq!(unknown.progress().unwrap().observed_sources, 0);
}
#[test]
fn concurrent_identity_steps_preserve_one_original_claim_and_complete_checkpoint() {
    let f = Fixture::new();
    f.journal(1, &[0]);
    f.begin();
    let other = Store::open(f.dir.path().join("migration.db"), &APP_KEY).unwrap();
    std::thread::scope(|scope| {
        let run = |store: &Store| {
            let gate = store.dispatch_guard().unwrap();
            store.step_archive_migration_identities(&gate).unwrap()
        };
        let first_store = &f.store;
        let second_store = &other;
        let first = scope.spawn(move || run(first_store));
        let second = scope.spawn(move || run(second_store));
        assert!(first.join().unwrap().identity_scan_complete);
        assert!(second.join().unwrap().identity_scan_complete);
    });
    let p = f.progress().unwrap();
    assert_eq!(p.visited_identities, 1);
    assert_eq!(p.newly_reserved_identities, 1);
    assert_eq!(
        f.store
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM commands WHERE projection_key=?1",
                [request_key(f.requests[0].1)],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
        1
    );
}
#[test]
fn historical_claim_has_no_live_publication_path_even_when_identity_scan_is_complete() {
    let f = Fixture::new();
    f.journal(1, &[0]);
    let freeze = f.begin();
    f.step().unwrap();
    let original = {
        let c = f.store.lock().unwrap();
        metadata_in(&c, &APP_KEY, f.project, f.requests[0].1)
            .unwrap()
            .unwrap()
    };
    let spec = RequestClaimSpec {
        epoch: freeze.manifest.epoch,
        expected_root_revision: 2,
        request_id: original.identity.request_id,
        project_id: f.project,
        conversation_id: f.conversation,
        turn_id: original.identity.turn_id,
        descriptor_digest: original.identity.descriptor_digest.clone(),
        lifecycle_guard: ProjectionGuard {
            key: format!("project.lifecycle.v1.{}", f.project),
            expected_revision: 0,
        },
    };
    let mut live = original;
    live.provenance = RequestProvenance::Live;
    let blobs = BlobStore::open(f.dir.path().join("blobs"), &APP_KEY).unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store
            .publish_fresh_archive_request(&gate, &blobs, &spec, &live, &[], &[]),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}

#[test]
fn observed_sources_reopen_exact_bytes_and_detect_later_original_fingerprint_changes() {
    let f = Fixture::new();
    let original = f.journal(1, &[0]);
    f.journal(2, &[0, 1]);
    let freeze = f.begin();
    f.step().unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let proof = f
        .store
        .open_observed_archive_migration_source(&gate, SourceNamespace::Journal, 1)
        .unwrap();
    assert_eq!(
        proof.receipt().authority,
        ArchiveSourceAuthority::ObservedLegacyReceipt
    );
    let bytes = f
        .store
        .read_archive_migration_source_segment(&gate, &proof, 0)
        .unwrap()
        .bytes;
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), original);
    assert!(matches!(
        f.store
            .open_observed_archive_migration_source(&gate, SourceNamespace::Journal, 2),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    {
        let c = f.store.lock().unwrap();
        let source = observations::read(&c, &APP_KEY, &freeze, SourceNamespace::Journal, 1)
            .unwrap()
            .unwrap();
        assert_eq!(source, proof.receipt().clone());
        c.execute(
            "UPDATE commands SET request_hash=?1 WHERE command_id='direct-chat-journal:1'",
            ["f".repeat(64)],
        )
        .unwrap();
    }
    assert!(matches!(
        f.store
            .open_observed_archive_migration_source(&gate, SourceNamespace::Journal, 1),
        Err(Error::IntegrityFailed)
    ));
}
#[test]
fn empty_source_steps_advance_root_and_do_not_claim_any_request() {
    let f = Fixture::new();
    f.journal(1, &[]);
    f.journal(2, &[]);
    f.begin();
    let first = f.step().unwrap();
    assert_eq!(first.journal_after_revision, 1);
    assert_eq!(first.visited_identities, 0);
    assert!(!first.identity_scan_complete);
    let second = f.step().unwrap();
    assert!(second.identity_scan_complete);
    assert_eq!(second.observed_sources, 2);
    assert_eq!(second.newly_reserved_identities, 0);
    assert!(matches!(
        f.store
            .inspect_request_claim(f.project, f.requests[0].1)
            .unwrap(),
        RequestClaimInspection::UnusedAtRoot { revision: 3, .. }
    ));
    let c = f.store.lock().unwrap();
    assert!(publication::activation(&c).is_err());
}

#[test]
fn large_legacy_source_reserves_identity_without_copying_oversized_body() {
    let f = Fixture::new();
    let mut original = f.journal(1, &[0]);
    original["conversations"][0]["turns"][0]["prompt"] =
        Value::String("a".repeat(10 * 1024 * 1024));
    let bytes = serde_json::to_string(&original).unwrap();
    // Model retained old bytes; the current aggregate commit limit stays 8 MiB.
    {
        let c = f.store.lock().unwrap();
        c.execute(
            "UPDATE commands SET projection_json=?1 WHERE command_id='direct-chat-journal:1'",
            [&bytes],
        )
        .unwrap();
        c.execute(
            "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
            params![&bytes, SourceNamespace::Journal.key()],
        )
        .unwrap();
    }
    f.begin();
    let progress = f.step().unwrap();
    assert!(progress.identity_scan_complete);
    assert_eq!(progress.newly_reserved_identities, 1);
    assert!(f
        .store
        .load_projection(&turn_key(f.project, f.requests[0].0))
        .unwrap()
        .is_none());
    let c = f.store.lock().unwrap();
    let metadata = metadata_in(&c, &APP_KEY, f.project, f.requests[0].1)
        .unwrap()
        .unwrap();
    assert!(serde_json::to_vec(&metadata).unwrap().len() < 1024);
    assert!(publication::activation(&c).is_err());
}
