use super::*;
use serde_json::json;
const APP_KEY: [u8; 32] = [197; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    project: Uuid,
    conversation: Uuid,
    requests: [Uuid; 4],
    quarantine: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("coverage.db"), &APP_KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &APP_KEY).unwrap();
        let project = Uuid::new_v4();
        let conversation = Uuid::new_v4();
        let requests = std::array::from_fn(|_| Uuid::new_v4());
        let turns: [Uuid; 4] = std::array::from_fn(|_| Uuid::new_v4());
        for n in 0..3 {
            let target = if n == 2 { Uuid::new_v4() } else { conversation };
            let body = json!({"conversations":[{"id":target,"projectId":project,"title":"original title","updatedAt":n+1,"workingCopyId":"original","turns":[{"id":turns[n],"commandId":requests[n],"phase":"interrupted","prompt":format!("original version {n}")}]}]});
            store
                .commit(
                    SourceNamespace::Journal.key(),
                    n as u64,
                    &format!("coverage-source-{n}"),
                    &body,
                    &[],
                )
                .unwrap();
        }
        let owner = application();
        store.commit_with_inventory(SourceNamespace::OutboxStages.key(),0,"coverage-input",&json!({"format":1,"identity":{"projectId":project,"conversationId":conversation,"turnId":turns[3],"originatingRequestId":requests[3]}}),&[],&[],&[],&CommitInventory{primary:owner.clone(),command:owner,companions:Default::default(),events:vec![]}).unwrap();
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
        let mut quarantine = None;
        while let Some(next) = store.prepare_next_archive_body_item(&gate).unwrap() {
            let reason = if matches!(
                next.item().kind(),
                ArchiveMigrationItemKind::ActiveTurn { .. }
            ) {
                if quarantine.is_none() {
                    quarantine = Some(next.publication_id());
                }
                ArchiveBodyQuarantine::OwnerEvidenceRequired
            } else {
                ArchiveBodyQuarantine::NativeValidationRequired
            };
            store
                .publish_archive_body_item(
                    &gate,
                    &blobs,
                    &next,
                    &ArchiveMappedBodyItem::Quarantine(reason),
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
        drop(gate);
        Self {
            _dir: dir,
            store,
            project,
            conversation,
            requests,
            quarantine: quarantine.unwrap(),
        }
    }
    fn complete(&self) -> ArchiveConversationCoverage {
        let gate = self.store.dispatch_guard().unwrap();
        let mut scan = self
            .store
            .begin_archive_conversation_coverage(&gate, self.quarantine)
            .unwrap();
        while let Some(page) = self
            .store
            .prepare_archive_conversation_coverage_page(&gate, &scan)
            .unwrap()
        {
            self.store
                .advance_archive_conversation_coverage(&gate, &mut scan, &page)
                .unwrap();
        }
        self.store
            .finish_archive_conversation_coverage(&gate, scan)
            .unwrap()
    }
}
#[test]
fn complete_coverage_includes_removed_original_turns_and_retained_inputs_without_other_conversations(
) {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let mut scan = f
        .store
        .begin_archive_conversation_coverage(&gate, f.quarantine)
        .unwrap();
    assert_eq!(scan.project_id(), f.project);
    assert_eq!(scan.conversation_id(), f.conversation);
    let mut pages = vec![];
    let mut prompts = vec![];
    while let Some(page) = f
        .store
        .prepare_archive_conversation_coverage_page(&gate, &scan)
        .unwrap()
    {
        pages.push((
            page.source().namespace,
            page.source().revision,
            page.items().len(),
        ));
        for item in page.items() {
            f.store
                .validate_archive_migration_item(&gate, item)
                .unwrap();
            if matches!(item.kind(), ArchiveMigrationItemKind::Turn { .. }) {
                let value: Value = serde_json::from_slice(item.canonical_body().unwrap()).unwrap();
                prompts.push(value["prompt"].as_str().unwrap().to_owned());
            }
        }
        f.store
            .advance_archive_conversation_coverage(&gate, &mut scan, &page)
            .unwrap();
    }
    assert_eq!(
        pages,
        vec![
            (SourceNamespace::Journal, 1, 2),
            (SourceNamespace::Journal, 2, 2),
            (SourceNamespace::Journal, 3, 0),
            (SourceNamespace::OutboxStages, 1, 0)
        ]
    );
    assert_eq!(prompts, vec!["original version 0", "original version 1"]);
    let proof = f
        .store
        .finish_archive_conversation_coverage(&gate, scan)
        .unwrap();
    let ids = proof
        .requests()
        .iter()
        .map(|r| r.identity.request_id)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        ids,
        [f.requests[0], f.requests[1], f.requests[3]]
            .into_iter()
            .collect()
    );
    assert!(matches!(
        proof
            .requests()
            .iter()
            .find(|r| r.identity.request_id == f.requests[3])
            .unwrap()
            .provenance,
        RequestProvenance::RetainedInput { .. }
    ));
    assert_eq!(proof.original_quarantine_publication(), f.quarantine);
    assert!(hash(proof.coverage_digest()));
    f.store
        .validate_archive_conversation_coverage(&gate, &proof)
        .unwrap();
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
}
#[test]
fn partial_scan_and_duplicate_or_foreign_page_cannot_claim_complete_coverage() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let scan = f
        .store
        .begin_archive_conversation_coverage(&gate, f.quarantine)
        .unwrap();
    assert!(f
        .store
        .finish_archive_conversation_coverage(&gate, scan)
        .is_err());
    let mut scan = f
        .store
        .begin_archive_conversation_coverage(&gate, f.quarantine)
        .unwrap();
    let page = f
        .store
        .prepare_archive_conversation_coverage_page(&gate, &scan)
        .unwrap()
        .unwrap();
    f.store
        .advance_archive_conversation_coverage(&gate, &mut scan, &page)
        .unwrap();
    assert!(f
        .store
        .advance_archive_conversation_coverage(&gate, &mut scan, &page)
        .is_err());
    assert!(f
        .store
        .begin_archive_conversation_coverage(&gate, Uuid::new_v4())
        .is_err());
}
#[test]
fn source_disappearance_or_changed_bytes_between_page_and_advance_stops_coverage() {
    for remove in [false, true] {
        let f = Fixture::new();
        let gate = f.store.dispatch_guard().unwrap();
        let mut scan = f
            .store
            .begin_archive_conversation_coverage(&gate, f.quarantine)
            .unwrap();
        let page = f
            .store
            .prepare_archive_conversation_coverage_page(&gate, &scan)
            .unwrap()
            .unwrap();
        let before = scan.seal.clone();
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if remove {
                c.execute(
                    "DELETE FROM commands WHERE command_id='coverage-source-0'",
                    [],
                )
                .unwrap();
            } else {
                c.execute("UPDATE commands SET projection_json=replace(projection_json,'original version 0','tampered version 0') WHERE command_id='coverage-source-0'",[]).unwrap();
            }
        }
        assert!(f
            .store
            .advance_archive_conversation_coverage(&gate, &mut scan, &page)
            .is_err());
        assert_eq!(scan.seal, before);
    }
}
#[test]
fn forged_scope_or_omitted_requests_are_rejected_by_keyed_coverage_seal() {
    let f = Fixture::new();
    let mut proof = f.complete();
    let gate = f.store.dispatch_guard().unwrap();
    proof.requests.pop();
    assert!(f
        .store
        .validate_archive_conversation_coverage(&gate, &proof)
        .is_err());
    let mut scan = f
        .store
        .begin_archive_conversation_coverage(&gate, f.quarantine)
        .unwrap();
    scan.binding.conversation = Uuid::new_v4();
    assert!(f
        .store
        .prepare_archive_conversation_coverage_page(&gate, &scan)
        .is_err());
}
#[test]
fn missing_original_quarantine_or_rolled_back_migration_head_invalidates_completed_coverage() {
    for remove_original in [false, true] {
        let f = Fixture::new();
        let proof = f.complete();
        let gate = f.store.dispatch_guard().unwrap();
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if remove_original {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [f.quarantine.to_string()],
                )
                .unwrap();
            } else {
                c.execute(
                    "UPDATE request_claim_head SET revision=0,commit_digest=NULL",
                    [],
                )
                .unwrap();
            }
        }
        assert!(f
            .store
            .validate_archive_conversation_coverage(&gate, &proof)
            .is_err());
    }
}
#[test]
fn coverage_observation_does_not_advance_durable_claim_or_source_authority() {
    let f = Fixture::new();
    let before=f.store.lock().unwrap().query_row("SELECT (SELECT COUNT(*) FROM commands),(SELECT revision FROM request_claim_head WHERE singleton=1)",[],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,u64>(1)?))).unwrap();
    let proof = f.complete();
    assert_eq!(proof.requests().len(), 3);
    let after=f.store.lock().unwrap().query_row("SELECT (SELECT COUNT(*) FROM commands),(SELECT revision FROM request_claim_head WHERE singleton=1)",[],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,u64>(1)?))).unwrap();
    assert_eq!(before, after);
}
