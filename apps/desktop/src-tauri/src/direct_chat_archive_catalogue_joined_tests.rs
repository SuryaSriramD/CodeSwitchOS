//! Actual desktop catalogue over encrypted native append records. Fixture-only
//! activation is not a production cutover or an installed performance result.
use super::super::store_fixture::Fixture;
use super::*;

fn request(f: &Fixture) -> models::CatalogueRequest {
    models::CatalogueRequest {
        conversation_id: None,
        project_ids: Some(vec![f.identity.project_id.to_string()]),
        query: Some("queued catalogue".into()),
        cursor: None,
        limit: Some(17),
    }
}

#[test]
fn catalogue_pages_beyond_legacy_conversation_limit_without_loading_journal() {
    let f = Fixture::new();
    let mut expected = BTreeSet::new();
    for index in 0..130 {
        let identity = f.seed_catalogue_conversation(
            &format!("Queued catalogue {index:03}"),
            if index % 2 == 0 {
                ChatProvider::Codex
            } else {
                ChatProvider::Claude
            },
            1000 + index,
        );
        expected.insert(identity.conversation_id.to_string());
    }
    let mut request = request(&f);
    let mut seen = BTreeSet::new();
    let mut last_time = u64::MAX;
    let mut pages = 0;
    loop {
        let page = read(&f.chat.backend, &request).unwrap();
        assert!(!page.conversations.is_empty());
        assert!(page.conversations.len() <= 17);
        for entry in page.conversations {
            assert_eq!(entry.project_id, f.identity.project_id.to_string());
            assert!(entry.updated_at <= last_time);
            last_time = entry.updated_at;
            assert!(seen.insert(entry.id));
            assert_eq!(entry.phase, Some(Phase::Queued));
            assert!(!entry.needs_attention);
        }
        pages += 1;
        assert!(pages <= 8);
        let Some(cursor) = page.next_cursor else {
            break;
        };
        request.cursor = Some(cursor);
    }
    assert_eq!(pages, 8);
    assert_eq!(seen, expected);
    let inner = f.chat.inner.lock().unwrap();
    assert!(inner.journal.conversations.is_empty());
    assert!(inner.active.is_empty());
    assert!(inner.evidence_identities.is_empty());
    assert_eq!(inner.revision, 0);
}

#[test]
fn catalogue_cursor_cannot_change_query_selection_or_project_scope() {
    let f = Fixture::new();
    let first = f.seed_catalogue_conversation("Queued catalogue first", ChatProvider::Claude, 10);
    f.seed_catalogue_conversation("Queued catalogue second", ChatProvider::Codex, 11);
    f.seed_catalogue_conversation("Queued catalogue third", ChatProvider::Claude, 12);
    let mut request = request(&f);
    request.limit = Some(2);
    let page = read(&f.chat.backend, &request).unwrap();
    assert_eq!(page.conversations.len(), 2);
    request.cursor = Some(page.next_cursor.unwrap());
    let mut changed = request.clone();
    changed.query = Some("other".into());
    assert!(read(&f.chat.backend, &changed).is_err());
    changed = request.clone();
    changed.conversation_id = Some(first.conversation_id.to_string());
    assert!(read(&f.chat.backend, &changed).is_err());
    changed = request.clone();
    changed.project_ids = Some(vec![Uuid::new_v4().to_string()]);
    assert!(read(&f.chat.backend, &changed).is_err());
    changed.project_ids = Some(vec![]);
    assert!(read(&f.chat.backend, &changed).is_err());
    let recovered = read(&f.chat.backend, &request).unwrap();
    assert_eq!(recovered.conversations.len(), 1);
    assert_eq!(
        recovered.conversations[0].id,
        first.conversation_id.to_string()
    );
    assert!(recovered.next_cursor.is_none());
}

#[test]
fn catalogue_rechecks_original_core_and_lifecycle_before_each_page() {
    for changed_core in [false, true] {
        let f = Fixture::new();
        f.seed_catalogue_conversation("Queued catalogue first", ChatProvider::Claude, 10);
        f.seed_catalogue_conversation("Queued catalogue second", ChatProvider::Codex, 11);
        let mut request = request(&f);
        request.limit = Some(1);
        request.cursor = read(&f.chat.backend, &request).unwrap().next_cursor;
        assert!(request.cursor.is_some());
        if changed_core {
            f.chat.backend.service.begin_execution_lifecycle().unwrap();
        } else {
            f.revoke_lifecycle();
        }
        assert!(read(&f.chat.backend, &request).is_err());
        assert!(f
            .chat
            .inner
            .lock()
            .unwrap()
            .journal
            .conversations
            .is_empty());
    }
}
