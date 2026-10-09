//! Real prepared content updates, with explicit disposable corruption only.
use super::*;
use crate::ordinary_history::mutation::blob_intent::{fail, Point};
use codeswitch_storage::ordinary_archive::ArchiveDomainAccountingBlocker;
use serde_json::json;
fn raw(f: &Fixture) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(f._directory.path().join("store.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "8b".repeat(32)))
        .unwrap();
    c
}
fn count(f: &Fixture) -> u64 {
    raw(f)
        .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}
fn publish(
    f: &Fixture,
    p: &PreparedOrdinaryHistoryUpdate,
) -> Result<codeswitch_storage::ordinary_archive::ArchivePublicationReceipt> {
    f.service
        .publish_ordinary_history_update(&f.session, &f.blobs, p)
}
fn append(f: &Fixture) -> PreparedOrdinaryHistoryAppend {
    let mut p = f.prepare();
    assert!(matches!(
        f.service
            .publish_ordinary_history_append(&f.session, &mut p)
            .unwrap(),
        RequestClaimCommit::Fresh { .. }
    ));
    p
}
fn key(f: &Fixture, p: &PreparedOrdinaryHistoryUpdate) -> String {
    format!(
        "ordinary.archive.v1.mutation-blob-intent.{}.{}",
        f.project,
        p.publication_id()
    )
}
fn command(f: &Fixture, p: &PreparedOrdinaryHistoryUpdate) -> String {
    format!(
        "ordinary-archive-mutation-blob-intent:v1:{}:{}",
        f.project,
        p.publication_id()
    )
}
fn census(f: &Fixture) -> codeswitch_storage::Result<Vec<ArchiveDomainAccountingBlocker>> {
    let gate = f.service.store.dispatch_guard()?;
    Ok(f.service
        .store
        .observe_archive_domain_origins(&gate, &f.blobs)?
        .blockers()
        .to_vec())
}
fn pending(f: &Fixture, p: &PreparedOrdinaryHistoryUpdate) -> ArchiveDomainAccountingBlocker {
    ArchiveDomainAccountingBlocker::UnpublishedMutationBlobIntent {
        project_id: f.project,
        request_id: p.original_request_id(),
        publication_id: p.publication_id(),
    }
}
fn owned(f: &Fixture, body: &[u8], references: usize) {
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    let row = inventory
        .resources
        .iter()
        .find(|v| v.resource.identity == reference(body).hash)
        .unwrap();
    assert_eq!(row.reference_count, references);
    assert_eq!(row.referenced_by_projects, vec![f.project.to_string()]);
    assert!(!row.physical_state_verified && !inventory.confirmation_available);
}
fn interrupt(f: &Fixture, p: &PreparedOrdinaryHistoryUpdate, point: Point) {
    fail(point);
    assert!(publish(f, p).is_err());
}
fn remove(f: &Fixture, body: &[u8]) {
    std::fs::remove_file(
        f._directory
            .path()
            .join("blobs")
            .join(format!("{}.blob", reference(body).hash)),
    )
    .unwrap();
}
#[test]
fn content_intent_precedes_put_and_exact_success_joins_census_without_releasing_active() {
    for point in [Point::IntentRetained, Point::BodiesStored] {
        let f = Fixture::new();
        let original = append(&f);
        let body = b"expected updated header";
        let p = f.update(&original, body);
        interrupt(&f, &p, point);
        assert_eq!(
            f.blobs.get(&reference(body)).is_ok(),
            point == Point::BodiesStored
        );
        owned(&f, body, 3);
        assert!(census(&f).unwrap().contains(&pending(&f, &p)));
        let first = f
            .service
            .store
            .authenticated_command_projection(&key(&f, &p), &command(&f, &p))
            .unwrap()
            .unwrap();
        let receipt = publish(&f, &p).unwrap();
        assert!(!receipt.receipt.duplicate);
        owned(&f, body, 6);
        assert!(census(&f).unwrap().is_empty());
        assert_eq!(
            f.service
                .store
                .authenticated_command_projection(&key(&f, &p), &command(&f, &p))
                .unwrap()
                .unwrap()
                .projection,
            first.projection
        );
        let gate = f.service.store.dispatch_guard().unwrap();
        let ArchiveRecordRead::Present(active) = f
            .service
            .store
            .read_archive_active_turn(&gate, f.project, original.identity().conversation_id)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(active.record.identity.as_ref(), Some(original.identity()));
    }
}
#[test]
fn damaged_intent_original_q_footprint_schema_or_head_refuses_before_put() {
    for kind in ["original", "q", "footprint", "schema", "head"] {
        let f = Fixture::new();
        let original = append(&f);
        let body = b"must not be staged";
        let p = f.update(&original, body);
        interrupt(&f, &p, Point::IntentRetained);
        let c = raw(&f);
        c.pragma_update(None, "foreign_keys", false).unwrap();
        let affected = match kind {
            "original" => c
                .execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [command(&f, &p)],
                )
                .unwrap(),
            "head" => c
                .execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [key(&f, &p)],
                )
                .unwrap(),
            "schema" => {
                c.pragma_update(None, "ignore_check_constraints", true)
                    .unwrap();
                c.execute("UPDATE events SET schema_version=2 WHERE kind='ordinaryArchiveMutationBlobIntentV1' AND project_id=?1",[f.project.to_string()]).unwrap()
            }
            _ => {
                let column = if kind == "q" {
                    "command_id"
                } else {
                    "json_extract(projection_json,'$.footprint.command')"
                };
                let sql=format!("SELECT {column} FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1");
                let id: String = c.query_row(&sql, [command(&f, &p)], |r| r.get(0)).unwrap();
                c.execute("DELETE FROM commands WHERE command_id=?1", [id])
                    .unwrap()
            }
        };
        assert_eq!(affected, 1);
        drop(c);
        let before = count(&f);
        assert!(publish(&f, &p).is_err(), "{kind}");
        assert_eq!(count(&f), before);
        assert!(f.blobs.get(&reference(body)).is_err());
        assert!(census(&f).map_or(true, |blockers| !blockers.is_empty()));
    }
}
#[test]
fn lost_final_ack_recovers_original_before_intent_or_current_body_reads() {
    let f = Fixture::new();
    let original = append(&f);
    let body = b"committed updated body";
    let p = f.update(&original, body);
    interrupt(&f, &p, Point::Committed);
    let before = count(&f);
    remove(&f, body);
    let c = raw(&f);
    c.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [key(&f, &p)]
        )
        .unwrap(),
        1
    );
    drop(c);
    let receipt = publish(&f, &p).unwrap();
    assert!(receipt.receipt.duplicate);
    assert_eq!(receipt.publication_id, p.publication_id());
    assert_eq!(count(&f), before);
    assert!(census(&f).is_err());
    assert!(f.blobs.get(&reference(body)).is_err());
}
#[test]
fn pending_loser_cannot_rebase_after_other_original_update() {
    let f = Fixture::new();
    let original = append(&f);
    let loser = f.update(&original, b"losing body");
    interrupt(&f, &loser, Point::IntentRetained);
    let winner = f.update(&original, b"winning body");
    publish(&f, &winner).unwrap();
    let before = count(&f);
    assert!(publish(&f, &loser).is_err());
    assert_eq!(count(&f), before);
    assert!(f.blobs.get(&reference(b"losing body")).is_err());
    owned(&f, b"losing body", 3);
    assert!(census(&f).unwrap().contains(&pending(&f, &loser)));
}
#[test]
fn deletion_or_core_restart_after_intent_never_puts_or_recreates_recipe() {
    for restart in [false, true] {
        let f = Fixture::new();
        let original = append(&f);
        let body = b"revoked pending body";
        let p = f.update(&original, body);
        interrupt(&f, &p, Point::IntentRetained);
        if restart {
            let _next = f.service.begin_execution_lifecycle().unwrap();
        } else {
            f.service.store.commit_with_inventory(&crate::project_lifecycle::project_lifecycle_key(f.project),0,"delete-before-update-put",
                &json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleting"}),&[],&[],&[],&codeswitch_storage::CommitInventory::project(&f.project.to_string(),0)).unwrap();
        }
        let before = count(&f);
        assert!(publish(&f, &p).is_err());
        assert_eq!(count(&f), before);
        assert!(f.blobs.get(&reference(body)).is_err());
        owned(&f, body, 3);
    }
}
#[test]
fn concurrent_original_conversations_share_hash_but_keep_distinct_expected_owners() {
    let f = Fixture::new();
    let a = append(&f);
    let b = append(&f);
    let body = b"same update hash";
    let x = f.update(&a, body);
    let y = f.update(&b, body);
    assert_ne!(x.publication_id(), y.publication_id());
    interrupt(&f, &x, Point::IntentRetained);
    interrupt(&f, &y, Point::IntentRetained);
    owned(&f, body, 6);
    std::thread::scope(|s| {
        let one = s.spawn(|| publish(&f, &x));
        let two = s.spawn(|| publish(&f, &y));
        let first = one.join();
        let second = two.join();
        assert!(!first.unwrap().unwrap().receipt.duplicate);
        assert!(!second.unwrap().unwrap().receipt.duplicate);
    });
    owned(&f, body, 12);
    assert!(census(&f).unwrap().is_empty());
}
#[test]
fn event_only_or_primary_only_intent_never_becomes_unrelated_absence() {
    for event_only in [false, true] {
        let f = Fixture::new();
        let original = append(&f);
        let p = f.update(&original, b"surviving expected owner");
        interrupt(&f, &p, Point::IntentRetained);
        let c = raw(&f);
        c.pragma_update(None, "foreign_keys", false).unwrap();
        let cmd = command(&f, &p);
        let name = key(&f, &p);
        assert_eq!(
            c.execute("DELETE FROM commands WHERE command_id=?1", [&cmd])
                .unwrap(),
            1
        );
        c.execute(
            "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
            [&cmd],
        )
        .unwrap();
        c.execute(
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            [&cmd],
        )
        .unwrap();
        if event_only {
            assert_eq!(
                c.execute("DELETE FROM projections WHERE projection_key=?1", [&name])
                    .unwrap(),
                1
            );
        } else {
            assert_eq!(c.execute("DELETE FROM events WHERE kind='ordinaryArchiveMutationBlobIntentV1' AND project_id=?1",[f.project.to_string()]).unwrap(),1);
        }
        drop(c);
        assert!(census(&f).map_or(true, |blockers| !blockers.is_empty()));
    }
}

#[test]
fn turn_and_unchanged_active_update_retains_both_bodies_before_partial_put() {
    let f = Fixture::new();
    let original = append(&f);
    let header = b"updated header without catalog change";
    let turn = b"updated original turn body";
    let p = f
        .service
        .prepare_ordinary_history_update(
            &f.session,
            &f.blobs,
            f.project,
            original.identity().request_id,
            |source| {
                let mut h = source.conversation.record.clone();
                h.body = reference(header);
                let prior = source.latest.turn.as_ref().unwrap();
                let mut t = prior.record.clone();
                t.body = reference(turn);
                Ok(OrdinaryHistoryUpdateContent {
                    conversation_body: header.to_vec(),
                    turn_body: Some(turn.to_vec()),
                    changes: vec![
                        ArchiveRecordChange::Conversation {
                            expected_revision: source.conversation.revision,
                            record: h,
                        },
                        ArchiveRecordChange::Turn {
                            expected_revision: prior.revision,
                            record: t,
                        },
                        ArchiveRecordChange::ActiveTurn {
                            expected_revision: source.active.revision,
                            record: source.active.record.clone(),
                        },
                    ],
                })
            },
        )
        .unwrap();
    interrupt(&f, &p, Point::HeaderStored);
    assert_eq!(f.blobs.get(&reference(header)).unwrap(), header);
    assert!(f.blobs.get(&reference(turn)).is_err());
    owned(&f, header, 3);
    owned(&f, turn, 3);
    assert!(census(&f).unwrap().contains(&pending(&f, &p)));
    publish(&f, &p).unwrap();
    owned(&f, header, 6);
    owned(&f, turn, 6);
    assert!(census(&f).unwrap().is_empty());
    let c = raw(&f);
    let count: u64 = c
        .query_row(
            "SELECT count(*) FROM commands WHERE command_id LIKE ?1",
            [format!("ordinary-record:{}:%", p.publication_id())],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        count, 3,
        "unchanged catalog and active identity need no discovery children"
    );
}
