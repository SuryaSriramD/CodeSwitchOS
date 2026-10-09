use super::*;
use crate::ordinary_history::reads::tests::Fixture;
use codeswitch_storage::{
    ordinary_archive::{
        ActiveTurnRecord, ProtectedRequestRecord, RequestProvenance, INDEXED_RECORD_FORMAT,
    },
    RequestIdentity,
};
fn query(project: Uuid) -> ArchiveCatalogQuery {
    ArchiveCatalogQuery {
        project_ids: vec![project],
        query: "exact".into(),
        provider: None,
        conversation_id: None,
        limit: 8,
        cursor: None,
    }
}
fn seed(
    f: &Fixture,
    native: &codeswitch_storage::ordinary_archive::ArchiveNativeSession,
    title: &str,
) -> (RequestIdentity, Uuid) {
    use codeswitch_storage::{
        ordinary_archive::{
            ArchiveDomainRecord, ArchiveProvider, ArchiveRecordChange, CatalogMetadata,
            IndexedConversationRecord, IndexedTurnRecord,
        },
        ProjectionGuard, RequestClaimInspection, RequestClaimSpec,
    };
    let gate = f.service.store.dispatch_guard().unwrap();
    let intent = f
        .service
        .store
        .mint_native_archive_conversation_request(&gate, native, f.project, Uuid::new_v4())
        .unwrap();
    let identity = RequestIdentity {
        request_id: intent.request_id(),
        project_id: f.project,
        conversation_id: intent.conversation_id(),
        turn_id: intent.turn_id(),
        descriptor_digest: "c".repeat(64),
    };
    let RequestClaimInspection::UnusedAtRoot { revision, .. } = f
        .service
        .store
        .inspect_request_claim(f.project, identity.request_id)
        .unwrap()
    else {
        panic!()
    };
    let spec = RequestClaimSpec {
        epoch: native.epoch(),
        expected_root_revision: revision,
        request_id: identity.request_id,
        project_id: f.project,
        conversation_id: identity.conversation_id,
        turn_id: identity.turn_id,
        descriptor_digest: identity.descriptor_digest.clone(),
        lifecycle_guard: ProjectionGuard {
            key: crate::project_lifecycle::project_lifecycle_key(f.project),
            expected_revision: 0,
        },
    };
    let original = ProtectedRequestRecord {
        format: 1,
        identity: identity.clone(),
        provenance: RequestProvenance::Live,
        publication_digest: None,
    };
    let domain = Uuid::new_v4();
    let changes = [
        ArchiveRecordChange::Conversation {
            expected_revision: 0,
            record: IndexedConversationRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: f.project,
                conversation_id: identity.conversation_id,
                body: f
                    .blobs
                    .put(&serde_json::to_vec(&serde_json::json!({"title": title})).unwrap())
                    .unwrap(),
                catalog: CatalogMetadata {
                    title: title.into(),
                    provider: ArchiveProvider::Codex,
                    updated_at: 1,
                    phase: None,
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
                body: f.blobs.put(br#"{"prompt":"exact turn"}"#).unwrap(),
                ordinal: 1,
                closed: false,
            },
        },
        ArchiveRecordChange::ActiveTurn {
            expected_revision: 0,
            record: ActiveTurnRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: f.project,
                conversation_id: identity.conversation_id,
                identity: Some(identity.clone()),
            },
        },
        ArchiveRecordChange::Domain {
            expected_revision: 0,
            record: ArchiveDomainRecord {
                format: INDEXED_RECORD_FORMAT,
                kind: ArchiveDomainKind::Handoff,
                project_id: f.project,
                id: domain,
                body: f.blobs.put(br#"{"source":"exact domain"}"#).unwrap(),
                legacy_source: None,
            },
        },
    ];
    assert!(matches!(
        f.service
            .store
            .publish_prepared_archive_request(
                &gate,
                &f.blobs,
                intent,
                &spec,
                &original,
                &changes,
                &[]
            )
            .unwrap(),
        codeswitch_storage::RequestClaimCommit::Fresh { .. }
    ));
    (identity, domain)
}
#[test]
fn catalog_title_filter_precedes_exact_projection_and_next_page_is_bounded() {
    let f = Fixture::new();
    let (_, _, native) = f.activate_empty();
    let mut domains = std::collections::BTreeMap::new();
    for _ in 0..9 {
        let (id, domain) = seed(&f, &native, "exact checkpoint title");
        domains.insert(id.conversation_id, domain);
    }
    seed(&f, &native, "unrelated title");
    let mut request = query(f.project);
    let mut seen = std::collections::BTreeSet::new();
    for expected in [8, 1] {
        let ArchiveRecordRead::Present(page) = f
            .service
            .search_ordinary_history_checkpoints(
                &f.session,
                &f.blobs,
                &request,
                |header| {
                    Ok(OrdinaryCheckpointSelection::Handoff(
                        domains[&header.record.conversation_id],
                    ))
                },
                |header, domain| {
                    assert_eq!(
                        domain.unwrap().record.id,
                        domains[&header.record.conversation_id]
                    );
                    Ok(header.record.conversation_id)
                },
            )
            .unwrap()
        else {
            panic!("actual selected originals unavailable")
        };
        assert_eq!(page.matches.len(), expected);
        assert_eq!(page.inspected_conversations, expected);
        assert_eq!(page.unavailable_conversations, 0);
        assert!(page.title_only);
        assert!(!page.discovery_complete);
        assert!(!page.execution_available);
        for id in page.matches {
            assert!(seen.insert(id));
        }
        request.cursor = page.next_cursor;
    }
    assert_eq!(seen.len(), 9);
    assert!(request.cursor.is_none());
}
#[test]
fn exact_missing_handoff_is_counted_without_header_only_projection() {
    let f = Fixture::new();
    let (id, _) = f.live_conversation();
    let ArchiveRecordRead::Present(page) = f
        .service
        .search_ordinary_history_checkpoints(
            &f.session,
            &f.blobs,
            &query(f.project),
            |_| Ok(OrdinaryCheckpointSelection::Handoff(Uuid::new_v4())),
            |_, _| -> Result<()> { panic!("missing exact source cannot expose body") },
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(page.inspected_conversations, 1);
    assert_eq!(page.unavailable_conversations, 1);
    assert!(page.matches.is_empty());
    let mut q = query(f.project);
    q.conversation_id = Some(id.conversation_id);
    q.provider = Some(codeswitch_storage::ordinary_archive::ArchiveProvider::Claude);
    let ArchiveRecordRead::Present(page) = f
        .service
        .search_ordinary_history_checkpoints(
            &f.session,
            &f.blobs,
            &q,
            |_| panic!("foreign provider filtered before body"),
            |_, _| Ok(()),
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(page.inspected_conversations, 0);
}
#[test]
fn unavailable_activation_scope_core_and_overlarge_limit_never_invoke_callbacks() {
    let f = Fixture::new();
    let read = |q: &ArchiveCatalogQuery| {
        f.service.search_ordinary_history_checkpoints(
            &f.session,
            &f.blobs,
            q,
            |_| panic!("no authorized activated source"),
            |_, _| Ok(()),
        )
    };
    assert!(matches!(
        read(&query(f.project)).unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    assert!(read(&query(Uuid::new_v4())).is_err());
    let mut q = query(f.project);
    q.limit = 9;
    assert!(read(&q).is_err());
    f.service.begin_execution_lifecycle().unwrap();
    assert!(read(&query(f.project)).is_err());
}
#[test]
fn later_projection_cannot_expose_an_earlier_checkpoint_whose_body_disappeared() {
    let f = Fixture::new();
    let (_, _, native) = f.activate_empty();
    let (a, ad) = seed(&f, &native, "exact earlier");
    let (b, bd) = seed(&f, &native, "exact later");
    let domains =
        std::collections::BTreeMap::from([(a.conversation_id, ad), (b.conversation_id, bd)]);
    let mut first_blob = None;
    let mut projected = 0;
    let result = f
        .service
        .search_ordinary_history_checkpoints(
            &f.session,
            &f.blobs,
            &query(f.project),
            |h| {
                Ok(OrdinaryCheckpointSelection::Handoff(
                    domains[&h.record.conversation_id],
                ))
            },
            |header, _| {
                projected += 1;
                if let Some(hash) = first_blob.take() {
                    std::fs::remove_file(f.dir.path().join("blobs").join(format!("{hash}.blob")))
                        .unwrap();
                } else {
                    first_blob = Some(header.record.body.hash.clone());
                }
                Ok(header.record.conversation_id)
            },
        )
        .unwrap();
    assert_eq!(projected, 2);
    assert!(matches!(result, ArchiveRecordRead::RecoveryRequired { .. }));
}
#[test]
fn no_checkpoint_in_authenticated_header_is_not_a_domain_absence_or_complete_scan() {
    let f = Fixture::new();
    f.live_conversation();
    let ArchiveRecordRead::Present(page) = f
        .service
        .search_ordinary_history_checkpoints(
            &f.session,
            &f.blobs,
            &query(f.project),
            |_| Ok(OrdinaryCheckpointSelection::NotPresent),
            |_, _| -> Result<()> { panic!("no DTO checkpoint selected") },
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(page.inspected_conversations, 1);
    assert!(page.matches.is_empty());
    assert_eq!(page.unavailable_conversations, 0);
    assert!(!page.discovery_complete);
}
#[test]
fn oversized_projection_refuses_entire_search_output() {
    let f = Fixture::new();
    f.live_conversation();
    assert!(f
        .service
        .search_ordinary_history_checkpoints(
            &f.session,
            &f.blobs,
            &query(f.project),
            |_| Ok(OrdinaryCheckpointSelection::HeaderOnly),
            |_, _| Ok("x".repeat(MAX_OUTPUT + 1)),
        )
        .is_err());
}
