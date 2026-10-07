use super::*;
use serde_json::json;
const APP_KEY: [u8; 32] = [229; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    project: Uuid,
    request: Uuid,
}
impl Fixture {
    fn new(revisions: u64, outbox: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("validation.db"), &APP_KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &APP_KEY).unwrap();
        let project = Uuid::new_v4();
        let conversation = Uuid::new_v4();
        let turn = Uuid::new_v4();
        let request = Uuid::new_v4();
        for revision in 1..=revisions {
            store.commit(SourceNamespace::Journal.key(),revision-1,&format!("validation-source-{revision}"),&json!({"conversations":[{"id":conversation,"projectId":project,"title":"original private title","updatedAt":revision,"turns":[{"id":turn,"commandId":request,"phase":"completed","prompt":format!("private version{revision}")}]}]}),&[]).unwrap();
        }
        if outbox {
            let owner = application();
            store.commit_with_inventory(SourceNamespace::OutboxStages.key(),0,"validation-stage",&json!({"format":1,"identity":{"projectId":project,"conversationId":conversation,"turnId":Uuid::new_v4(),"originatingRequestId":Uuid::new_v4()}}),&[],&[],&[],&CommitInventory{primary:owner.clone(),command:owner,companions:Default::default(),events:vec![]}).unwrap();
        }
        let gate = store.dispatch_guard().unwrap();
        store
            .begin_archive_migration(&gate, &"d".repeat(64), 0)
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
                    &ArchiveMappedBodyItem::Quarantine(
                        ArchiveBodyQuarantine::NativeValidationRequired,
                    ),
                )
                .unwrap();
        }
        drop(gate);
        Self {
            dir,
            store,
            project,
            request,
        }
    }
    fn progress(&self) -> Result<ArchiveSourceValidationProgress> {
        let gate = self.store.dispatch_guard()?;
        self.store
            .archive_migration_source_validation_progress(&gate)
    }
    fn step(&self) -> Result<ArchiveSourceValidationProgress> {
        let gate = self.store.dispatch_guard()?;
        self.store.step_archive_migration_source_validation(&gate)
    }
}
#[test]
fn final_source_chain_covers_every_journal_version_and_outbox_without_clearing_quarantine() {
    let f = Fixture::new(2, true);
    let before = request_claims::original_request_projection_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        f.project,
        f.request,
    )
    .unwrap()
    .unwrap();
    assert!(!f.progress().unwrap().sources_complete);
    let first = f.step().unwrap();
    assert_eq!(first.validated_sources, 1);
    assert!(!first.sources_complete);
    let second = f.step().unwrap();
    assert_eq!(second.journal_after_revision, 2);
    assert!(!second.sources_complete);
    let final_progress = f.step().unwrap();
    assert!(final_progress.sources_complete);
    assert_eq!(
        (
            final_progress.validated_sources,
            final_progress.validated_journal_items,
            final_progress.unresolved_quarantines
        ),
        (3, 6, 6)
    );
    let gate = f.store.dispatch_guard().unwrap();
    let identity = f.store.archive_identity_migration_progress(&gate).unwrap();
    assert_eq!(identity.observed_source_chain, final_progress.source_chain);
    assert_eq!(
        f.store
            .archive_body_migration_progress(&gate)
            .unwrap()
            .visited_items,
        6
    );
    drop(gate);
    let after = request_claims::original_request_projection_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        f.project,
        f.request,
    )
    .unwrap()
    .unwrap();
    assert_eq!(before.projection, after.projection);
    assert_eq!(before.result, after.result);
    let reopened = Store::open(f.dir.path().join("validation.db"), &APP_KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert_eq!(
        reopened
            .archive_migration_source_validation_progress(&gate)
            .unwrap(),
        final_progress
    );
    assert!(matches!(
        publication::activation(&reopened.lock().unwrap()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
#[test]
fn empty_source_ranges_need_an_explicit_persisted_validation_marker() {
    let f = Fixture::new(0, false);
    assert!(!f.progress().unwrap().sources_complete);
    let before = request_claims::historical_root_state(&f.store.lock().unwrap(), &APP_KEY)
        .unwrap()
        .unwrap();
    let progress = f.step().unwrap();
    assert!(progress.sources_complete);
    assert_eq!(
        (
            progress.validated_sources,
            progress.validated_journal_items,
            progress.unresolved_quarantines
        ),
        (0, 0, 0)
    );
    let after = request_claims::historical_root_state(&f.store.lock().unwrap(), &APP_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(after.1, before.1 + 1);
    assert_eq!(f.step().unwrap(), progress);
    assert_eq!(
        request_claims::historical_root_state(&f.store.lock().unwrap(), &APP_KEY)
            .unwrap()
            .unwrap(),
        after
    );
    let reopened = Store::open(f.dir.path().join("validation.db"), &APP_KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert!(
        reopened
            .archive_migration_source_validation_progress(&gate)
            .unwrap()
            .sources_complete
    );
}
#[test]
fn final_validation_refuses_changed_older_source_and_missing_original_or_observation() {
    for mode in 0..3 {
        let f = Fixture::new(2, false);
        let root =
            request_claims::historical_root_state(&f.store.lock().unwrap(), &APP_KEY).unwrap();
        let c = f.store.lock().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        match mode {
            0 => {
                let raw:String=c.query_row("SELECT projection_json FROM commands WHERE command_id='validation-source-1'",[],|r|r.get(0)).unwrap();
                let altered = raw.replace("private version1", "changed version1");
                assert_eq!(raw.len(), altered.len());
                c.execute(
                    "UPDATE commands SET projection_json=?1 WHERE command_id='validation-source-1'",
                    [altered],
                )
                .unwrap();
            }
            1 => {
                c.execute(
                    "DELETE FROM commands WHERE command_id='validation-source-1'",
                    [],
                )
                .unwrap();
            }
            _ => {
                c.execute("DELETE FROM projections WHERE projection_key LIKE 'ordinary.archive.v1.migration-source.%'",[]).unwrap();
            }
        };
        drop(c);
        assert!(f.step().is_err());
        assert_eq!(
            request_claims::historical_root_state(&f.store.lock().unwrap(), &APP_KEY).unwrap(),
            root
        );
    }
}
#[test]
fn validation_cursor_rollback_cannot_reopen_against_surviving_root_authority() {
    for remove_command in [false, true] {
        let f = Fixture::new(2, false);
        let before = f.store.load_projection(KEY).unwrap().unwrap();
        f.step().unwrap();
        let latest = f.store.latest_command_id(KEY).unwrap().unwrap();
        let c = f.store.lock().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        if remove_command {
            c.execute("DELETE FROM commands WHERE command_id=?1", [latest])
                .unwrap();
        }
        c.execute(
            "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
            params![
                before.revision,
                serde_json::to_string(&before.value).unwrap(),
                KEY
            ],
        )
        .unwrap();
        drop(c);
        assert!(f.progress().is_err());
        assert!(f.step().is_err());
    }
}
#[test]
fn validation_step_faults_roll_back_and_final_lost_ack_does_not_repeat_root_advance() {
    use observation::CommitBoundary::*;
    for boundary in [
        TransactionOpened,
        EventStaged,
        EventsStaged,
        ProjectionStaged,
        BeforeCommit,
        Committed,
    ] {
        let f = Fixture::new(1, false);
        let before = request_claims::historical_root_state(&f.store.lock().unwrap(), &APP_KEY)
            .unwrap()
            .unwrap();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .step_archive_migration_source_validation_observed(&gate, |seen| if seen == boundary {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            })
            .is_err());
        drop(gate);
        assert_eq!(
            f.progress().unwrap().sources_complete,
            boundary == Committed
        );
        assert!(f.step().unwrap().sources_complete);
        let after = request_claims::historical_root_state(&f.store.lock().unwrap(), &APP_KEY)
            .unwrap()
            .unwrap();
        assert_eq!(after.1, before.1 + 1);
    }
}
#[test]
fn absent_validation_preserves_original_body_checkpoint_serialization_and_mac() {
    let f = Fixture::new(1, false);
    let c = f.store.lock().unwrap();
    let proof = inventory::authenticated_latest_projection_in(&c, KEY)
        .unwrap()
        .unwrap();
    let publication = Uuid::parse_str(&proof.command_id).unwrap();
    let (_, record) = original(&c, &APP_KEY, publication).unwrap().unwrap();
    assert!(record.validation.is_none());
    let mut old = <Hmac<Sha256> as Mac>::new_from_slice(&APP_KEY).unwrap();
    old.update(b"CodeSwitchOS/ordinary-archive/body-checkpoint/v1\0");
    old.update(
        &serde_json::to_vec(&(
            record.format,
            record.publication_id,
            record.root_revision,
            &record.progress,
            record.source.as_ref().unwrap(),
            record.item_ordinal,
            &record.item_digest,
            &record.mapping_digest,
            record.project_id,
            record.originating_request_id,
            &record.binding_digest,
            record.quarantine,
        ))
        .unwrap(),
    );
    assert_eq!(hex::encode(old.finalize().into_bytes()), record.mac);
    let value = serde_json::to_value(record).unwrap();
    assert!(value.get("validation").is_none());
    assert!(value.get("source").unwrap().is_object());
}
