//! Genuine project-history reads and selection mutations across deletion fences.
//! Exact historical ACKs remain observations; they cannot reopen body access.
use super::*;
use crate::project_lifecycle::project_lifecycle_key;

fn lifecycle(f: &Fixture, state: &str) {
    f.service.store.commit_with_inventory(
        &project_lifecycle_key(f.project), 0, "history-lifecycle-fence",
        &serde_json::json!({"schema_version":1,"project_id":f.project,"generation":1,"state":state}),
        &[], &[], &[], &codeswitch_storage::CommitInventory::project(&f.project.to_string(),0),
    ).unwrap();
}
fn scope(f: &Fixture) -> HistoryScope {
    HistoryScope {
        expected_project_id: f.project,
        expected_project_revision: f.project_revision(),
    }
}
fn list_request(f: &Fixture) -> HistoryListRequest {
    HistoryListRequest {
        expected_project_id: f.project,
        expected_project_revision: f.project_revision(),
        expected_history_revision: None,
        after: 0,
        limit: 16,
    }
}
fn context_request(f: &Fixture, selection: u64) -> HistoryContextRequest {
    HistoryContextRequest {
        expected_project_id: f.project,
        expected_project_revision: f.project_revision(),
        expected_selection_revision: selection,
        max_bytes: 8192,
        excluded_pins: vec![],
    }
}
fn read_request(f: &Fixture, id: Uuid, hash: &str) -> HistoryReadRequest {
    HistoryReadRequest {
        expected_project_id: f.project,
        expected_project_revision: f.project_revision(),
        conversation_id: id,
        raw_hash: hash.into(),
        after: 0,
        limit: 16,
    }
}
fn final_receipt(f: &Fixture, mutation: HistoryMutationRequest) -> HistoryReceipt {
    f.service
        .get_project_history_receipt(
            &f.session,
            &HistoryReceiptRequest {
                project_id: f.project,
                mutation,
            },
        )
        .unwrap()
        .unwrap()
}

#[test]
fn non_active_project_refuses_all_fresh_history_content_routes_without_writes() {
    for state in ["deleting", "deleted"] {
        let f = Fixture::new();
        let (_, original) = f.import("Access-controlled historical cobalt text.");
        let read = f.read(original.conversation_ids[0]);
        let select = f.selection(vec![read.sections[0].pin.clone()]);
        f.service
            .select_project_history_context(&f.session, &select)
            .unwrap();
        let selection = f.list().selection_revision;
        lifecycle(&f, state);
        let before = f.facts();
        assert!(matches!(
            f.service.get_project_history(&f.session, &list_request(&f)),
            Err(Error::Permission(_))
        ));
        assert!(matches!(
            f.service.read_project_history(
                &f.session,
                &read_request(
                    &f,
                    read.conversation.conversation_id,
                    &read.conversation.raw_hash
                ),
                &f.blobs
            ),
            Err(Error::Permission(_))
        ));
        assert!(matches!(
            f.service.search_project_history(
                &f.session,
                &HistorySearchRequest {
                    expected_project_id: f.project,
                    expected_project_revision: f.project_revision(),
                    query: "cobalt".into(),
                    limit: 16
                }
            ),
            Err(Error::Permission(_))
        ));
        assert!(matches!(
            f.service.export_project_history(
                &f.session,
                &HistoryExportRequest {
                    expected_project_id: f.project,
                    expected_project_revision: f.project_revision(),
                    records: vec![HistoryExportPin {
                        conversation_id: read.conversation.conversation_id,
                        raw_hash: read.conversation.raw_hash.clone()
                    }]
                },
                &f.blobs
            ),
            Err(Error::Permission(_))
        ));
        assert!(matches!(
            f.service.preview_project_history_context(
                &f.session,
                &context_request(&f, selection),
                &f.blobs
            ),
            Err(Error::Permission(_))
        ));
        assert!(matches!(
            f.service
                .retrieve_project_history_context(&f.session, &scope(&f), selection, &f.blobs),
            Err(Error::Permission(_))
        ));
        assert!(matches!(
            f.service
                .project_history_discovery_root(&f.session, &scope(&f)),
            Err(Error::Permission(_))
        ));
        assert!(matches!(
            f.service.preview_project_history(
                &f.session,
                &HistoryPreviewRequest {
                    expected_project_id: f.project,
                    expected_project_revision: f.project_revision(),
                    format: HistoryInputFormat::Text,
                    file_name: "fresh.txt".into(),
                    content: "No new preview".into()
                }
            ),
            Err(Error::Permission(_))
        ));
        assert_eq!(f.facts(), before);
    }
}

#[test]
fn exact_selection_and_import_acks_survive_deletion_without_restoring_private_body() {
    for state in ["deleting", "deleted"] {
        let f = Fixture::new();
        let (import, imported) = f.import("Historical acknowledgments preserve original identity.");
        let read = f.read(imported.conversation_ids[0]);
        let select = f.selection(vec![read.sections[0].pin.clone()]);
        LOST_ACK.set(true);
        assert!(f
            .service
            .select_project_history_context(&f.session, &select)
            .is_err());
        let selection = final_receipt(&f, HistoryMutationRequest::SelectContext(select.clone()));
        let fresh = f.selection(vec![]);
        lifecycle(&f, state);
        std::fs::remove_file(
            f.dir
                .path()
                .join("blobs")
                .join(format!("{}.blob", read.conversation.raw_hash)),
        )
        .unwrap();
        let before = f.facts();
        let recovered = f
            .service
            .select_project_history_context(&f.session, &select)
            .unwrap();
        assert!(recovered.duplicate);
        assert_eq!(
            serde_json::to_value(&recovered).unwrap(),
            serde_json::to_value(&selection).unwrap()
        );
        assert!(
            f.service
                .import_project_history(&f.session, &import, None, &f.blobs)
                .unwrap()
                .duplicate
        );
        assert!(final_receipt(&f, HistoryMutationRequest::Import(import)).duplicate);
        assert!(matches!(
            f.service.select_project_history_context(&f.session, &fresh),
            Err(Error::Permission(_))
        ));
        assert!(f
            .service
            .read_project_history(
                &f.session,
                &read_request(
                    &f,
                    read.conversation.conversation_id,
                    &read.conversation.raw_hash
                ),
                &f.blobs
            )
            .is_err());
        assert_eq!(
            std::fs::read_dir(f.dir.path().join("blobs"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(f.facts(), before);
    }
}

#[test]
fn retrieved_context_carries_lifecycle_guard_for_later_publication() {
    let f = Fixture::new();
    let (_, imported) = f.import("Exact guarded original context.");
    let read = f.read(imported.conversation_ids[0]);
    f.service
        .select_project_history_context(
            &f.session,
            &f.selection(vec![read.sections[0].pin.clone()]),
        )
        .unwrap();
    let selected = f.list().selection_revision;
    let retrieved = f
        .service
        .retrieve_project_history_context(&f.session, &scope(&f), selected, &f.blobs)
        .unwrap();
    assert_eq!(retrieved.evidence.len(), 1);
    assert_eq!(
        retrieved
            .guards
            .iter()
            .filter(|guard| guard.key == project_lifecycle_key(f.project))
            .count(),
        1
    );
    assert_eq!(
        retrieved
            .guards
            .iter()
            .find(|guard| guard.key == project_lifecycle_key(f.project))
            .unwrap()
            .expected_revision,
        0
    );
    lifecycle(&f, "deleting");
    let before = f.facts();
    assert!(f
        .service
        .store
        .commit_guarded(
            "fixture.history-context-use",
            0,
            "stale-history-context",
            &serde_json::json!({"selected":true}),
            &[],
            &retrieved.guards
        )
        .is_err());
    assert!(f
        .service
        .store
        .load_projection("fixture.history-context-use")
        .unwrap()
        .is_none());
    assert_eq!(f.facts(), before);
}

#[test]
fn missing_or_corrupt_lifecycle_is_recovery_not_content_access() {
    for damage in ["missing", "corrupt"] {
        let f = Fixture::new();
        let (original, imported) = f.import("Retained lifecycle authority cannot disappear.");
        let read = f.read(imported.conversation_ids[0]);
        let fresh = f.selection(vec![]);
        lifecycle(&f, "active");
        let c = rusqlite::Connection::open(f.dir.path().join("history.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "57".repeat(32)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        let sql = if damage == "missing" {
            "DELETE FROM projections WHERE projection_key=?1"
        } else {
            "UPDATE projections SET value_json='{}' WHERE projection_key=?1"
        };
        assert_eq!(
            c.execute(sql, [project_lifecycle_key(f.project)]).unwrap(),
            1
        );
        drop(c);
        let before = f.facts();
        assert!(f
            .service
            .get_project_history(&f.session, &list_request(&f))
            .is_err());
        assert!(f
            .service
            .read_project_history(
                &f.session,
                &read_request(
                    &f,
                    read.conversation.conversation_id,
                    &read.conversation.raw_hash
                ),
                &f.blobs
            )
            .is_err());
        assert!(f
            .service
            .select_project_history_context(&f.session, &fresh)
            .is_err());
        assert!(f
            .service
            .retrieve_project_history_context(&f.session, &scope(&f), 0, &f.blobs)
            .is_err());
        // Only the exact original ACK is recovered. No content/preview grant is
        // created, even when the deletion authority itself is damaged.
        assert!(final_receipt(&f, HistoryMutationRequest::Import(original)).duplicate);
        assert_eq!(f.facts(), before);
    }
}

#[test]
fn deleting_empty_history_is_not_a_fresh_context_or_discovery_scope() {
    let f = Fixture::new();
    let fresh = f.selection(vec![]);
    lifecycle(&f, "deleting");
    let before = f.facts();
    assert!(f
        .service
        .get_project_history(&f.session, &list_request(&f))
        .is_err());
    assert!(f
        .service
        .retrieve_project_history_context(&f.session, &scope(&f), 0, &f.blobs)
        .is_err());
    assert!(f
        .service
        .preview_project_history_context(&f.session, &context_request(&f, 0), &f.blobs)
        .is_err());
    assert!(f
        .service
        .project_history_discovery_root(&f.session, &scope(&f))
        .is_err());
    assert!(f
        .service
        .select_project_history_context(&f.session, &fresh)
        .is_err());
    assert!(f
        .service
        .store
        .load_projection(&key(f.project))
        .unwrap()
        .is_none());
    assert_eq!(f.facts(), before);
}
