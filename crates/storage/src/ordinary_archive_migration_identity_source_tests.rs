use super::*;
use serde_json::json;
const APP_KEY: [u8; 32] = [219; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    original: Value,
    project: Uuid,
    conversation: Uuid,
    requests: Vec<(Uuid, Uuid)>,
}
impl Fixture {
    fn new(count: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("identities.db"), &APP_KEY).unwrap();
        let project = Uuid::new_v4();
        let conversation = Uuid::new_v4();
        let requests = (0..count)
            .map(|_| (Uuid::new_v4(), Uuid::new_v4()))
            .collect::<Vec<_>>();
        let original = json!({"conversations":[{"id":conversation,"projectId":project,"turns":requests.iter().map(|(turn,request)|json!({"id":turn,"commandId":request,"prompt":"original bytes"})).collect::<Vec<_>>()}]});
        store
            .commit(
                SourceNamespace::Journal.key(),
                0,
                "identity-cache-source",
                &original,
                &[],
            )
            .unwrap();
        Self {
            _dir: dir,
            store,
            original,
            project,
            conversation,
            requests,
        }
    }
    fn begin(&self) -> ArchiveIdentitySourceOwner {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .begin_archive_migration(&gate, &"c".repeat(64), 0)
            .unwrap();
        self.store
            .open_archive_identity_source_owner(&gate)
            .unwrap()
            .unwrap()
    }
    fn step(&self, owner: &ArchiveIdentitySourceOwner) -> Result<ArchiveIdentityMigrationProgress> {
        let gate = self.store.dispatch_guard()?;
        self.store
            .step_archive_migration_identities_from_source(&gate, owner)
    }
}
#[test]
fn cached_identity_pass_reserves_originals_then_retained_orphans_without_fresh_authority() {
    let f = Fixture::new(3);
    let orphan = Uuid::new_v4();
    let owner = application();
    f.store.commit_with_inventory(SourceNamespace::OutboxStages.key(),0,"orphan-stage",&json!({"format":1,"identity":{"projectId":f.project,"conversationId":f.conversation,"turnId":Uuid::new_v4(),"originatingRequestId":orphan}}),&[],&[],&[],&CommitInventory{primary:owner.clone(),command:owner,companions:Default::default(),events:vec![]}).unwrap();
    let owner = f.begin();
    assert_eq!(owner.identity_count(), 3);
    for count in 1..=3 {
        let p = f.step(&owner).unwrap();
        assert_eq!(p.visited_identities, count);
        assert_eq!(p.newly_reserved_identities, count);
        assert!(!p.identity_scan_complete);
    }
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .open_archive_identity_source_owner(&gate)
        .unwrap()
        .is_none());
    let p = f.store.step_archive_migration_identities(&gate).unwrap();
    assert!(p.identity_scan_complete);
    assert_eq!(p.visited_identities, 4);
    drop(gate);
    let c = f.store.lock().unwrap();
    for (_, request) in &f.requests {
        let metadata = metadata_in(&c, &APP_KEY, f.project, *request)
            .unwrap()
            .unwrap();
        assert!(matches!(
            metadata.provenance,
            RequestProvenance::FrozenJournal { .. }
        ));
        assert!(metadata.publication_digest.is_none());
    }
    assert!(matches!(
        metadata_in(&c, &APP_KEY, f.project, orphan)
            .unwrap()
            .unwrap()
            .provenance,
        RequestProvenance::RetainedInput { .. }
    ));
    assert!(matches!(
        publication::activation(&c),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
#[test]
fn cached_identity_source_change_cannot_mark_last_identity_complete() {
    let f = Fixture::new(2);
    let owner = f.begin();
    let mut changed = f.original.clone();
    changed["conversations"][0]["turns"][1]["prompt"] = json!("modified bytes");
    let original = serde_json::to_string(&f.original).unwrap();
    let modified = serde_json::to_string(&changed).unwrap();
    assert_eq!(original.len(), modified.len());
    f.store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET projection_json=?1 WHERE command_id='identity-cache-source'",
            [modified],
        )
        .unwrap();
    assert_eq!(f.step(&owner).unwrap().visited_identities, 1);
    assert!(f.step(&owner).is_err());
    let c = f.store.lock().unwrap();
    assert!(metadata_in(&c, &APP_KEY, f.project, f.requests[0].1)
        .unwrap()
        .is_some());
    assert!(metadata_in(&c, &APP_KEY, f.project, f.requests[1].1)
        .unwrap()
        .is_none());
    drop(c);
    f.store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET projection_json=?1 WHERE command_id='identity-cache-source'",
            [original],
        )
        .unwrap();
    let p = f.step(&owner).unwrap();
    assert!(p.identity_scan_complete);
    assert_eq!(p.visited_identities, 2);
}
#[test]
fn cached_identity_step_rollback_and_lost_ack_preserve_one_claim_per_original() {
    use observation::CommitBoundary::*;
    for boundary in [
        TransactionOpened,
        EventStaged,
        EventsStaged,
        ProjectionStaged,
        BeforeCommit,
        Committed,
    ] {
        let f = Fixture::new(2);
        let owner = f.begin();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .step_archive_migration_identities_cached(&gate, Some(&owner), |stage| {
                if stage == boundary {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            })
            .is_err());
        let p = f.store.archive_identity_migration_progress(&gate).unwrap();
        assert_eq!(p.visited_identities, u64::from(boundary == Committed));
        drop(gate);
        loop {
            if f.step(&owner).unwrap().identity_scan_complete {
                break;
            }
        }
        let c = f.store.lock().unwrap();
        let count:u64=c.query_row("SELECT count(*) FROM projections WHERE projection_key LIKE 'ordinary.archive.v1.request.%'",[],|r|r.get(0)).unwrap();
        assert_eq!(count, 2);
    }
}
#[test]
fn empty_journal_identity_cache_still_records_source_and_cross_store_owner_fails() {
    let empty = Fixture::new(0);
    let owner = empty.begin();
    assert_eq!(owner.identity_count(), 0);
    let p = empty.step(&owner).unwrap();
    assert!(p.identity_scan_complete);
    assert_eq!((p.observed_sources, p.visited_identities), (1, 0));
    let first = Fixture::new(2);
    let owner = first.begin();
    let other = Fixture::new(2);
    let _ = other.begin();
    assert!(other.step(&owner).is_err());
    let gate = other.store.dispatch_guard().unwrap();
    assert_eq!(
        other
            .store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .visited_identities,
        0
    );
}
