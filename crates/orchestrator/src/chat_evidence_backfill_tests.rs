use super::*;
use crate::{Actor, Command, Operation};
use codeswitch_storage::Store;

struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    blobs: BlobStore,
    project: Uuid,
    conversation: Uuid,
    turn: Uuid,
    request: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[56; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let project = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Legacy fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap()
            .project
            .unwrap()
            .id
            .parse()
            .unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[56; 32]).unwrap();
        Self {
            dir,
            service,
            session,
            blobs,
            project,
            conversation: Uuid::new_v4(),
            turn: Uuid::new_v4(),
            request: Uuid::new_v4(),
        }
    }
    fn snapshot(&self, events: Value) -> Value {
        json!({"conversations":[{"id":self.conversation,"projectId":self.project,"title":"Original chat","updatedAt":123,"provider":"codex","turns":[{"id":self.turn,"commandId":self.request,"prompt":"Original prompt","phase":"completed","events":events,"usage":null,"error":null}]}]})
    }
    fn save(&self, revision: u64, snapshot: &Value) {
        self.service
            .save_direct_chat_journal(&self.session, revision, snapshot)
            .unwrap();
    }
    fn all(&self) -> Vec<ChatEvidenceEvent> {
        let mut result = Vec::new();
        let mut after = None;
        let mut through = None;
        loop {
            let page = self
                .service
                .read_chat_evidence(
                    &self.session,
                    self.project,
                    self.conversation,
                    after,
                    through,
                    16,
                )
                .unwrap();
            after = page.next_revision;
            through = page.through_revision;
            for batch in page.batches {
                result.extend(batch.events);
            }
            if !page.has_more {
                return result;
            }
        }
    }
}

#[test]
fn backfill_recovers_old_view_entries_and_versions_with_original_identity_and_no_raw_claim() {
    let f = Fixture::new();
    f.save(0, &f.snapshot(json!([{"sequence":1,"kind":"message","text":"Earlier partial"},{"sequence":2,"kind":"command","text":"Provider claimed exit 0"}])));
    f.save(1, &f.snapshot(json!([{"sequence":1,"kind":"message","text":"Earlier complete"},{"sequence":2,"kind":"command","text":"Provider claimed exit 0"}])));
    f.save(
        2,
        &f.snapshot(json!([{"sequence":2,"kind":"command","text":"Provider claimed exit 0"}])),
    );
    let originals = f
        .service
        .store
        .command_ids_page(JOURNAL, None, None, 128)
        .unwrap()
        .entries
        .into_iter()
        .map(|entry| {
            (
                entry.command_id.clone(),
                f.service
                    .store
                    .load_command_evidence(JOURNAL, &entry.command_id)
                    .unwrap()
                    .unwrap()
                    .projection,
            )
        })
        .collect::<Vec<_>>();
    let mut progress = f
        .service
        .backfill_chat_evidence_step(&f.session, &f.blobs, 1)
        .unwrap();
    // Acknowledgment loss and process reopen resume from the cursor committed
    // with the first recovered event; they do not append it a second time.
    assert_eq!(progress.recovered_observations, 1);
    let Fixture {
        dir,
        service,
        session: _,
        blobs,
        project,
        conversation,
        turn,
        request,
    } = f;
    drop(service);
    let service =
        CoordinatorService::new(Store::open(dir.path().join("store.db"), &[56; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let f = Fixture {
        dir,
        service,
        session,
        blobs,
        project,
        conversation,
        turn,
        request,
    };
    for _ in 0..30 {
        progress = f
            .service
            .backfill_chat_evidence_step(&f.session, &f.blobs, 2)
            .unwrap();
        if progress.complete {
            break;
        }
    }
    assert!(progress.complete);
    assert_eq!(progress.through_journal_revision, 3);
    assert_eq!(progress.recovered_observations, 5);
    assert_eq!(progress.repeated_snapshots, 6);
    let events = f.all();
    assert_eq!(events.len(), 5);
    assert!(events.iter().all(|event| event.identity.turn_id == f.turn
        && event.identity.originating_request_id == f.request
        && event.identity.run_id.is_none()));
    let mut texts = Vec::new();
    for event in &events {
        let ChatEvidenceData::HistoricalSnapshot { source, text, .. } = &event.data else {
            panic!("historical event promoted to native evidence")
        };
        assert_eq!(source.projection_key, JOURNAL);
        assert!(!source.omissions.is_empty());
        assert_eq!(source.snapshot_sha256.len(), 64);
        assert!(matches!(event.raw, RawChatEvidence::Unavailable { .. }));
        texts.push(text.as_str());
    }
    assert!(texts.contains(&"Earlier partial"));
    assert!(texts.contains(&"Earlier complete"));
    assert_eq!(
        texts
            .iter()
            .filter(|text| **text == "Provider claimed exit 0")
            .count(),
        1
    );
    for (command, original) in originals {
        assert_eq!(
            f.service
                .store
                .load_command_evidence(JOURNAL, &command)
                .unwrap()
                .unwrap()
                .projection,
            original
        );
    }
    assert_eq!(
        f.service
            .backfill_chat_evidence_step(&f.session, &f.blobs, 32)
            .unwrap()
            .recovered_observations,
        5
    );
}

#[test]
fn backfill_pins_source_watermark_and_preserves_empty_imported_conversations() {
    let f = Fixture::new();
    let mut snapshot = f.snapshot(json!([]));
    snapshot["conversations"].as_array_mut().unwrap().push(json!({"id":Uuid::new_v4(),"projectId":f.project,"turns":[],"legacyHistory":{"reference":"original-import"}}));
    f.save(0, &snapshot);
    let first = f
        .service
        .backfill_chat_evidence_step(&f.session, &f.blobs, 1)
        .unwrap();
    assert_eq!(first.through_journal_revision, 1);
    f.save(1, &f.snapshot(json!([{"sequence":1,"kind":"message","text":"Later journal response outside frozen source"}])));
    let mut progress = first;
    for _ in 0..10 {
        progress = f
            .service
            .backfill_chat_evidence_step(&f.session, &f.blobs, 2)
            .unwrap();
        if progress.complete {
            break;
        }
    }
    assert!(progress.complete);
    assert_eq!(progress.through_journal_revision, 1);
    assert_eq!(progress.empty_conversation_snapshots, 1);
    assert_eq!(f.all().len(), 2);
    assert!(f
        .service
        .store
        .load_projection(JOURNAL)
        .unwrap()
        .unwrap()
        .value
        .to_string()
        .contains("Later journal response"));
}

#[test]
fn pending_deletion_and_unknown_original_shapes_do_not_advance_backfill_as_complete() {
    let f = Fixture::new();
    f.save(0, &f.snapshot(json!([])));
    f.service
        .store
        .commit_with_inventory(
            &crate::project_lifecycle::project_lifecycle_key(f.project),
            0,
            "delete-project",
            &json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleting"}),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    assert!(f
        .service
        .backfill_chat_evidence_step(&f.session, &f.blobs, 1)
        .is_err());
    assert!(f
        .service
        .chat_evidence_backfill_progress(&f.session)
        .unwrap()
        .is_some_and(|state| !state.complete && state.recovered_observations == 0));
    assert!(f
        .service
        .store
        .load_projection(&head_key(f.conversation))
        .unwrap()
        .is_none());
    let malformed = Fixture::new();
    malformed.save(0, &json!({"conversations":[{"id":malformed.conversation,"projectId":malformed.project,"turns":[{"events":[]}]}]}));
    assert!(malformed
        .service
        .backfill_chat_evidence_step(&malformed.session, &malformed.blobs, 32)
        .is_err());
    assert!(malformed
        .service
        .chat_evidence_backfill_progress(&malformed.session)
        .unwrap()
        .is_some_and(|state| !state.complete && state.recovered_observations == 0));
}

#[test]
fn deleted_project_is_omitted_without_blocking_other_projects_in_the_original_snapshot() {
    let f = Fixture::new();
    let deleted = Uuid::new_v4();
    let deleted_conversation = Uuid::new_v4();
    let mut snapshot = f.snapshot(json!([]));
    let mut removed = snapshot["conversations"][0].clone();
    removed["projectId"] = json!(deleted);
    removed["id"] = json!(deleted_conversation);
    removed["turns"][0]["prompt"] = json!("ERASED_SECRET_SENTINEL");
    snapshot["conversations"]
        .as_array_mut()
        .unwrap()
        .insert(0, removed);
    f.save(0, &snapshot);
    f.service
        .store
        .commit_with_inventory(
            &crate::project_lifecycle::project_lifecycle_key(deleted),
            0,
            "deleted",
            &json!({"schema_version":1,"project_id":deleted,"generation":4,"state":"deleted"}),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&deleted.to_string(), 0),
        )
        .unwrap();
    let mut progress = f
        .service
        .backfill_chat_evidence_step(&f.session, &f.blobs, 1)
        .unwrap();
    assert_eq!(progress.deleted_project_snapshot_entries, 1);
    for _ in 0..10 {
        progress = f
            .service
            .backfill_chat_evidence_step(&f.session, &f.blobs, 2)
            .unwrap();
        if progress.complete {
            break;
        }
    }
    assert!(progress.complete);
    assert_eq!(progress.deleted_project_snapshot_entries, 2);
    assert_eq!(progress.recovered_observations, 2);
    assert!(f
        .service
        .store
        .load_projection(&head_key(deleted_conversation))
        .unwrap()
        .is_none());
    assert_eq!(f.all().len(), 2);
    let events = f
        .service
        .store
        .replay(&deleted.to_string(), 0, 128)
        .unwrap();
    assert_eq!(events.len(), 2);
    for event in events {
        assert_eq!(event.kind, "projectHistoryOmitted");
        assert_eq!(event.payload["reason"], "projectDeleted");
        assert_eq!(event.payload["lifecycleGeneration"], 4);
        assert!(!event.payload.to_string().contains("ERASED_SECRET_SENTINEL"));
    }
    assert_eq!(
        f.service
            .store
            .load_projection(JOURNAL)
            .unwrap()
            .unwrap()
            .value,
        snapshot
    );
}

#[test]
fn empty_initial_watermark_is_durable_and_omission_rejects_a_stale_lifecycle_guard() {
    let f = Fixture::new();
    let mut progress = f
        .service
        .initialize_chat_evidence_backfill(&f.session)
        .unwrap();
    assert!(progress.complete);
    assert_eq!(progress.through_journal_revision, 0);
    f.save(0, &f.snapshot(json!([])));
    assert_eq!(
        f.service
            .backfill_chat_evidence_step(&f.session, &f.blobs, 1)
            .unwrap()
            .through_journal_revision,
        0
    );
    let key = crate::project_lifecycle::project_lifecycle_key(f.project);
    f.service
        .store
        .commit_with_inventory(
            &key,
            0,
            "deleted",
            &json!({"schema_version":1,"project_id":f.project,"generation":2,"state":"deleted"}),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    let stale =
        crate::project_lifecycle::project_lifecycle_snapshot(&f.service.store, f.project).unwrap();
    f.service
        .store
        .commit_with_inventory(
            &key,
            1,
            "new-tombstone",
            &json!({"schema_version":1,"project_id":f.project,"generation":3,"state":"deleted"}),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    let previous = progress.revision;
    assert!(save_state_with_omission(
        &f.service,
        &f.session,
        &mut progress,
        Some((
            NewEvent::new(
                f.project.to_string(),
                "projectHistoryOmitted",
                json!({"reason":"projectDeleted"})
            ),
            stale.projection_guard
        ))
    )
    .is_err());
    assert_eq!(
        f.service
            .chat_evidence_backfill_progress(&f.session)
            .unwrap()
            .unwrap()
            .revision,
        previous
    );
    assert!(f
        .service
        .store
        .replay(&f.project.to_string(), 0, 128)
        .unwrap()
        .iter()
        .all(|event| event.kind != "projectHistoryOmitted"));
}

#[test]
fn empty_imported_view_with_unknown_ownership_cannot_be_skipped_as_inspected() {
    let f = Fixture::new();
    f.save(0, &json!({"conversations":[{"id":f.conversation,"turns":[],"legacyHistory":{"reference":"unattributed"}}]}));
    assert!(f
        .service
        .backfill_chat_evidence_step(&f.session, &f.blobs, 32)
        .is_err());
    let progress = f
        .service
        .chat_evidence_backfill_progress(&f.session)
        .unwrap()
        .unwrap();
    assert!(!progress.complete);
    assert_eq!(progress.after_journal_revision, 0);
    assert_eq!(progress.empty_conversation_snapshots, 0);
}
