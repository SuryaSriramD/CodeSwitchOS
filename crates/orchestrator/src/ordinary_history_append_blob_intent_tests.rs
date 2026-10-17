//! Actual direct publisher; activation remains the existing test-only stub.
use super::*;
use crate::ordinary_history::append::blob_intent::{fail, Point};
use codeswitch_storage::ordinary_archive::ArchiveDomainAccountingBlocker;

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
fn intent_key(p: &PreparedOrdinaryHistoryAppend) -> String {
    format!(
        "ordinary.archive.v1.blob-intent.{}.{}",
        p.identity().project_id,
        p.identity().request_id
    )
}
fn command(p: &PreparedOrdinaryHistoryAppend) -> String {
    format!(
        "ordinary-archive-blob-intent:v1:{}:{}",
        p.identity().project_id,
        p.identity().request_id
    )
}
fn owned(f: &Fixture, bytes: &[u8], expected_references: usize) {
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    let expected = inventory
        .resources
        .iter()
        .find(|v| v.resource.identity == reference(bytes).hash)
        .unwrap();
    assert_eq!(expected.reference_count, expected_references);
    assert_eq!(expected.referenced_by_projects, vec![f.project.to_string()]);
    assert!(!expected.physical_state_verified && !inventory.confirmation_available);
}
fn census(f: &Fixture) -> codeswitch_storage::Result<Vec<ArchiveDomainAccountingBlocker>> {
    let gate = f.service.store.dispatch_guard()?;
    Ok(f.service
        .store
        .observe_archive_domain_origins(&gate, &f.blobs)?
        .blockers()
        .to_vec())
}
fn assert_blocked(f: &Fixture) {
    match census(f) {
        Err(_) => {}
        Ok(blockers) => assert!(!blockers.is_empty()),
    }
}
fn interrupted(f: &Fixture, p: &mut PreparedOrdinaryHistoryAppend, point: Point) {
    fail(point);
    assert!(f
        .service
        .publish_ordinary_history_append(&f.session, p)
        .is_err());
}
fn remove_blob(f: &Fixture, body: &[u8]) {
    std::fs::remove_file(
        f._directory
            .path()
            .join("blobs")
            .join(format!("{}.blob", reference(body).hash)),
    )
    .unwrap();
}

#[test]
fn original_intent_precedes_both_body_puts_and_unmatched_intent_blocks_accounting() {
    let f = Fixture::new();
    let mut p = f.prepare();
    interrupted(&f, &mut p, Point::IntentRetained);
    assert!(f.blobs.get(&reference(b"original header")).is_err());
    assert!(f.blobs.get(&reference(b"original turn")).is_err());
    owned(&f, b"original header", 3);
    owned(&f, b"original turn", 3);
    let blockers = census(&f).unwrap();
    assert!(blockers.contains(
        &ArchiveDomainAccountingBlocker::UnpublishedAppendBlobIntent {
            project_id: f.project,
            request_id: p.identity().request_id,
        }
    ));
    let old = f
        .service
        .store
        .authenticated_command_projection(&intent_key(&p), &command(&p))
        .unwrap()
        .unwrap();
    assert!(matches!(
        f.service
            .publish_ordinary_history_append(&f.session, &mut p)
            .unwrap(),
        RequestClaimCommit::Fresh { .. }
    ));
    assert_eq!(
        f.service
            .store
            .authenticated_command_projection(&intent_key(&p), &command(&p))
            .unwrap()
            .unwrap()
            .projection,
        old.projection
    );
    assert!(census(&f).unwrap().is_empty());
}

#[test]
fn partial_and_complete_body_put_loss_preserve_exact_expected_references() {
    for point in [Point::HeaderStored, Point::BodiesStored] {
        let f = Fixture::new();
        let mut p = f.prepare();
        interrupted(&f, &mut p, point);
        assert_eq!(
            f.blobs.get(&reference(b"original header")).unwrap(),
            b"original header"
        );
        assert_eq!(
            f.blobs.get(&reference(b"original turn")).is_ok(),
            point == Point::BodiesStored
        );
        owned(&f, b"original header", 3);
        owned(&f, b"original turn", 3);
        assert!(matches!(
            f.service
                .publish_ordinary_history_append(&f.session, &mut p)
                .unwrap(),
            RequestClaimCommit::Fresh { .. }
        ));
        assert!(census(&f).unwrap().is_empty());
    }
}

#[test]
fn damaged_original_q_footprint_or_event_schema_refuses_before_first_put() {
    for kind in ["original", "q", "footprint", "schema", "head"] {
        let f = Fixture::new();
        let mut p = f.prepare();
        interrupted(&f, &mut p, Point::IntentRetained);
        let c = raw(&f);
        c.pragma_update(None, "foreign_keys", false).unwrap();
        let affected = match kind {
            "original" => c
                .execute("DELETE FROM commands WHERE command_id=?1", [command(&p)])
                .unwrap(),
            "head" => c
                .execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [intent_key(&p)],
                )
                .unwrap(),
            "schema" => {
                c.pragma_update(None, "ignore_check_constraints", true)
                    .unwrap();
                c.execute("UPDATE events SET schema_version=2 WHERE kind='ordinaryArchiveBlobIntentV1' AND project_id=?1", [f.project.to_string()]).unwrap()
            }
            _ => {
                let column = if kind == "q" {
                    "command_id"
                } else {
                    "json_extract(projection_json,'$.footprint.command')"
                };
                let sql = format!("SELECT {column} FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1");
                let id: String = c.query_row(&sql, [command(&p)], |r| r.get(0)).unwrap();
                c.execute("DELETE FROM commands WHERE command_id=?1", [id])
                    .unwrap()
            }
        };
        assert_eq!(affected, 1);
        drop(c);
        let before = count(&f);
        assert!(f
            .service
            .publish_ordinary_history_append(&f.session, &mut p)
            .is_err());
        assert_eq!(count(&f), before);
        assert!(f.blobs.get(&reference(b"original header")).is_err());
        assert!(f.blobs.get(&reference(b"original turn")).is_err());
        assert_blocked(&f);
    }
}

#[test]
fn committed_lost_reply_recovers_only_existing_after_expected_head_and_body_loss() {
    let f = Fixture::new();
    let mut p = f.prepare();
    interrupted(&f, &mut p, Point::ClaimCommitted);
    let c = raw(&f);
    c.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [intent_key(&p)]
        )
        .unwrap(),
        1
    );
    drop(c);
    remove_blob(&f, b"original header");
    remove_blob(&f, b"original turn");
    let before = count(&f);
    for _ in 0..2 {
        let RequestClaimCommit::Existing { receipt } = f
            .service
            .publish_ordinary_history_append(&f.session, &mut p)
            .unwrap()
        else {
            panic!("lost Fresh cannot be reconstructed")
        };
        assert!(receipt.duplicate);
    }
    assert_eq!(count(&f), before);
    assert!(f.blobs.get(&reference(b"original header")).is_err());
    assert_blocked(&f);
}

#[test]
fn deletion_or_restarted_core_after_intent_never_puts_or_replaces_original() {
    for restart in [false, true] {
        let f = Fixture::new();
        let mut p = f.prepare();
        interrupted(&f, &mut p, Point::IntentRetained);
        if restart {
            let next = f.service.begin_execution_lifecycle().unwrap();
            let before = count(&f);
            assert!(f
                .service
                .publish_ordinary_history_append(&next, &mut p)
                .is_err());
            assert_eq!(count(&f), before);
        } else {
            let key = crate::project_lifecycle::project_lifecycle_key(f.project);
            let revision = f
                .service
                .store
                .load_projection(&key)
                .unwrap()
                .map_or(0, |p| p.revision);
            f.service.store.commit_with_inventory(&key, revision, &Uuid::new_v4().to_string(),
                &serde_json::json!({"schema_version":1,"project_id":f.project,"generation":revision+1,"state":"deleting"}),
                &[], &[], &[], &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0)).unwrap();
            let before = count(&f);
            assert!(f
                .service
                .publish_ordinary_history_append(&f.session, &mut p)
                .is_err());
            assert_eq!(count(&f), before);
        }
        owned(&f, b"original header", 3);
        assert!(f.blobs.get(&reference(b"original header")).is_err());
    }
}

#[test]
fn globally_occupied_original_uuid_cannot_become_fresh_after_intent() {
    let f = Fixture::new();
    let mut p = f.prepare();
    interrupted(&f, &mut p, Point::IntentRetained);
    f.service
        .store
        .commit(
            "other.original.fixture",
            0,
            &p.identity().request_id.to_string(),
            &serde_json::json!({"occupied":true}),
            &[],
        )
        .unwrap();
    let before = count(&f);
    assert!(f
        .service
        .publish_ordinary_history_append(&f.session, &mut p)
        .is_err());
    assert_eq!(count(&f), before);
    assert!(f.blobs.get(&reference(b"original header")).is_err());
    owned(&f, b"original header", 3);
    assert!(!census(&f).unwrap().is_empty());
}

#[test]
fn concurrent_native_originals_share_blobs_without_sharing_intent_or_claim() {
    let f = Fixture::new();
    let first = f.prepare();
    let second = f.prepare();
    let ids = [first.identity().request_id, second.identity().request_id];
    assert_ne!(ids[0], ids[1]);
    std::thread::scope(|scope| {
        let service = &f.service;
        let session = &f.session;
        let launch = |mut p| {
            scope.spawn(move || {
                matches!(
                    service
                        .publish_ordinary_history_append(session, &mut p)
                        .unwrap(),
                    RequestClaimCommit::Fresh { .. }
                )
            })
        };
        let a = launch(first);
        let b = launch(second);
        let a = a.join();
        let b = b.join();
        assert!(a.unwrap() && b.unwrap());
    });
    let c = raw(&f);
    let intents: u64 = c.query_row("SELECT count(*) FROM commands WHERE projection_key LIKE 'ordinary.archive.v1.blob-intent.%'", [], |r| r.get(0)).unwrap();
    assert_eq!(intents, 2);
    owned(&f, b"original header", 12);
    assert!(census(&f).unwrap().is_empty());
}

#[test]
fn event_only_or_primary_only_intent_survivor_is_never_absent_from_census() {
    for event_only in [false, true] {
        let f = Fixture::new();
        let mut p = f.prepare();
        interrupted(&f, &mut p, Point::IntentRetained);
        let c = raw(&f);
        c.pragma_update(None, "foreign_keys", false).unwrap();
        // Deliberately leave either the fixed event or private primary while
        // removing that original's naming rows. No other receipt is modified.
        for table in ["commands", "data_inventory_commits"] {
            assert_eq!(
                c.execute(
                    &format!("DELETE FROM {table} WHERE command_id=?1"),
                    [command(&p)]
                )
                .unwrap(),
                1
            );
        }
        c.execute("DELETE FROM data_inventory_records WHERE (record_kind='command' AND record_id=?1) OR (record_kind='projection' AND record_id=?2)", rusqlite::params![command(&p), intent_key(&p)]).unwrap();
        if event_only {
            assert_eq!(
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [intent_key(&p)]
                )
                .unwrap(),
                1
            );
        } else {
            assert_eq!(
                c.execute(
                    "DELETE FROM events WHERE kind='ordinaryArchiveBlobIntentV1' AND project_id=?1",
                    [f.project.to_string()]
                )
                .unwrap(),
                1
            );
        }
        drop(c);
        assert_blocked(&f);
    }
}

#[test]
fn identical_expected_hash_across_projects_is_shared_before_any_body_exists() {
    let f = Fixture::new();
    let root = f._directory.path().join("other-project");
    std::fs::create_dir(&root).unwrap();
    use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
    let catalog = f.service.project_catalog(&f.session).unwrap();
    let other = f
        .service
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: "Other expected owner".into(),
                    root_path: root.to_string_lossy().into(),
                },
            },
        )
        .unwrap()
        .project_id;
    let mut first = f.prepare();
    let mut second = f.prepare_for(other);
    interrupted(&f, &mut first, Point::IntentRetained);
    interrupted(&f, &mut second, Point::IntentRetained);
    assert!(f.blobs.get(&reference(b"original header")).is_err());
    let mut projects = vec![f.project.to_string(), other.to_string()];
    projects.sort();
    for project in &projects {
        let inventory = f.service.store.project_deletion_inventory(project).unwrap();
        for body in [b"original header".as_slice(), b"original turn".as_slice()] {
            let entry = inventory
                .resources
                .iter()
                .find(|v| v.resource.identity == reference(body).hash)
                .unwrap();
            assert_eq!(entry.reference_count, 6);
            assert_eq!(entry.referenced_by_projects, projects);
            assert!(entry.shared);
            assert!(!entry.physical_state_verified && !inventory.confirmation_available);
        }
    }
    let blockers = census(&f).unwrap();
    for p in [&first, &second] {
        assert!(blockers.contains(
            &ArchiveDomainAccountingBlocker::UnpublishedAppendBlobIntent {
                project_id: p.identity().project_id,
                request_id: p.identity().request_id,
            }
        ));
    }
}

#[test]
fn existing_append_with_unchanged_catalog_accounts_the_actual_four_child_publication() {
    let f = Fixture::new();
    let mut first = f.prepare();
    f.service
        .publish_ordinary_history_append(&f.session, &mut first)
        .unwrap();
    let close = f
        .service
        .prepare_ordinary_history_update(
            &f.session,
            &f.blobs,
            f.project,
            first.identity().request_id,
            |source| {
                let mut header = source.conversation.record.clone();
                let mut turn = source
                    .latest
                    .turn
                    .clone()
                    .ok_or_else(|| invalid("turn absent"))?;
                header.closed_through_ordinal = header.last_turn_ordinal;
                turn.record.closed = true;
                Ok(OrdinaryHistoryUpdateContent {
                    conversation_body: source.conversation.body.clone(),
                    turn_body: Some(turn.body.clone()),
                    changes: vec![
                        ArchiveRecordChange::Conversation {
                            expected_revision: source.conversation.revision,
                            record: header,
                        },
                        ArchiveRecordChange::Turn {
                            expected_revision: turn.revision,
                            record: turn.record,
                        },
                    ],
                })
            },
        )
        .unwrap();
    f.service
        .publish_ordinary_history_update(&f.session, &f.blobs, &close)
        .unwrap();
    {
        // Explicit pure settlement classifier stub, just like this fixture's
        // activation stub. This exercises storage publication, not real native
        // process settlement or an accepting provider.
        let gate = f.service.store.dispatch_guard().unwrap();
        let writers = f
            .service
            .store
            .observe_direct_chat_writer_keys(&gate)
            .unwrap();
        let activity = f
            .service
            .store
            .authenticated_projection_from_latest_primary_with_dispatch(
                &gate,
                "project.activity.commit-head.v1",
                "project.activity.registry.v1",
            )
            .unwrap();
        let intent = f
            .service
            .store
            .prepare_archive_writer_settlement(&gate, first.identity(), &writers, &activity)
            .unwrap();
        f.service
            .store
            .publish_archive_writer_settlement(&gate, &intent, &writers, &activity, |_, _, _, _| {
                Ok(())
            })
            .unwrap();
    }
    let native = f
        .service
        .mint_ordinary_history_request(
            &f.session,
            f.project,
            Some(first.identity().conversation_id),
        )
        .unwrap();
    let mut second = f
        .service
        .prepare_ordinary_history_append(
            &f.session,
            &f.blobs,
            native,
            b"second original input",
            |baseline, id| {
                let ArchiveAppendBaseline::Existing { header, active, .. } = baseline else {
                    panic!()
                };
                let mut record = header.record.clone();
                record.last_turn_ordinal += 1;
                // No catalog field changes: index::catalog_head emits no child.
                let turn = b"second turn".to_vec();
                Ok(OrdinaryHistoryUpdateContent {
                    conversation_body: header.body.clone(),
                    turn_body: Some(turn.clone()),
                    changes: vec![
                        ArchiveRecordChange::Conversation {
                            expected_revision: header.revision,
                            record,
                        },
                        ArchiveRecordChange::Turn {
                            expected_revision: 0,
                            record: IndexedTurnRecord {
                                format: INDEXED_RECORD_FORMAT,
                                identity: id.clone(),
                                body: reference(&turn),
                                ordinal: 2,
                                closed: false,
                            },
                        },
                        ArchiveRecordChange::ActiveTurn {
                            expected_revision: active.revision,
                            record: ActiveTurnRecord {
                                format: INDEXED_RECORD_FORMAT,
                                project_id: id.project_id,
                                conversation_id: id.conversation_id,
                                identity: Some(id.clone()),
                            },
                        },
                    ],
                })
            },
        )
        .unwrap();
    assert!(matches!(
        f.service
            .publish_ordinary_history_append(&f.session, &mut second)
            .unwrap(),
        RequestClaimCommit::Fresh { .. }
    ));
    let c = raw(&f);
    let children: u64 = c
        .query_row(
            "SELECT count(*) FROM commands WHERE command_id LIKE ?1",
            [format!(
                "ordinary-record:{}:%",
                second.identity().request_id
            )],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(children, 4);
    assert!(census(&f).unwrap().is_empty());
}
