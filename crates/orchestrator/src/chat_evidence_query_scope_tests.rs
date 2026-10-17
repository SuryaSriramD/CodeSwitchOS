use super::*;
use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};

fn search(f: &Fixture, request: &AppendChatEvidence) -> ChatEvidenceSearchRequest {
    ChatEvidenceSearchRequest {
        project_id: f.project,
        query: "original".into(),
        conversation_id: Some(request.identity.conversation_id),
        provider: Some(Provider::Codex),
        kind: Some(ChatEvidenceKind::UserMessage),
        limit: 1,
    }
}
fn exact(f: &Fixture, request: &AppendChatEvidence) -> ChatEvidenceEventRequest {
    ChatEvidenceEventRequest {
        project_id: f.project,
        conversation_id: request.identity.conversation_id,
        command_id: request.command_id,
        event_id: request.observations[0].event_id,
    }
}
fn navigate(f: &Fixture, operation: ProjectOpenOperation) {
    let catalog = f.service.project_catalog(&f.session).unwrap();
    f.service
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation,
            },
        )
        .unwrap();
}
fn remove_from_catalog(f: &Fixture) {
    let other = f._dir.path().join("other-project");
    std::fs::create_dir(&other).unwrap();
    navigate(
        f,
        ProjectOpenOperation::Register {
            name: "Other selected project".into(),
            root_path: other.to_string_lossy().into(),
        },
    );
    navigate(
        f,
        ProjectOpenOperation::Remove {
            project_id: f.project,
        },
    );
    assert!(!f
        .service
        .project_catalog(&f.session)
        .unwrap()
        .projects
        .iter()
        .any(|p| p.id == f.project.to_string()));
}
#[test]
fn actual_navigation_removal_refuses_retained_chat_search_and_exact_read() {
    let f = Fixture::new();
    let request = f.request();
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &request)
        .unwrap();
    let query = search(&f, &request);
    let selected = exact(&f, &request);
    assert_eq!(
        f.service
            .search_chat_evidence(&f.session, &query)
            .unwrap()
            .matches
            .len(),
        1
    );
    f.service
        .read_chat_evidence_event(&f.session, &selected)
        .unwrap();
    remove_from_catalog(&f);
    // Navigation preserves the exact original, and active lifecycle alone is
    // still true. Neither condition grants access to the removed project.
    assert_eq!(
        active_project_fence(&f.service.store, f.project)
            .unwrap()
            .generation,
        0
    );
    exact_event(
        &f.service,
        f.project,
        selected.conversation_id,
        selected.command_id,
        selected.event_id,
    )
    .unwrap();
    assert!(matches!(
        f.service.search_chat_evidence(&f.session, &query),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service.read_chat_evidence_event(&f.session, &selected),
        Err(Error::Permission(_))
    ));
    let mut empty = query;
    empty.query.clear();
    assert!(matches!(
        f.service.search_chat_evidence(&f.session, &empty),
        Err(Error::Permission(_))
    ));
}
#[test]
fn final_scope_fence_rejects_navigation_or_lifecycle_change_after_original_read() {
    for change_catalog in [true, false] {
        let f = Fixture::new();
        let request = f.request();
        f.service
            .append_chat_evidence(&f.session, &f.blobs, &request)
            .unwrap();
        let before = read_scope(&f.service, &f.session, f.project).unwrap();
        let selected = exact(&f, &request);
        exact_event(
            &f.service,
            f.project,
            selected.conversation_id,
            selected.command_id,
            selected.event_id,
        )
        .unwrap();
        if change_catalog {
            remove_from_catalog(&f);
        } else {
            f.service.store.commit_with_inventory(
                &crate::project_lifecycle::project_lifecycle_key(f.project), 0,
                "history-scope-active-revision", &serde_json::json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"active"}),
                &[], &[], &[], &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
            ).unwrap();
        }
        assert!(matches!(
            revalidate_scope(&f.service, &f.session, f.project, &before),
            Err(Error::Permission(_))
        ));
    }
}
#[test]
fn restored_catalog_access_rereads_original_and_old_core_never_survives() {
    let f = Fixture::new();
    let request = f.request();
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &request)
        .unwrap();
    let before = read_scope(&f.service, &f.session, f.project).unwrap();
    remove_from_catalog(&f);
    navigate(
        &f,
        ProjectOpenOperation::Register {
            name: "Restored original".into(),
            root_path: f._dir.path().join("project").to_string_lossy().into(),
        },
    );
    // A later authorized read may return the retained original. The old access
    // observation cannot be reused across remove/restore (an ABA transition).
    assert!(revalidate_scope(&f.service, &f.session, f.project, &before).is_err());
    let result = f
        .service
        .read_chat_evidence_event(&f.session, &exact(&f, &request))
        .unwrap();
    assert_eq!(result.event.command_id, request.command_id);
    f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .search_chat_evidence(&f.session, &search(&f, &request))
        .is_err());
    assert!(f
        .service
        .read_chat_evidence_event(&f.session, &exact(&f, &request))
        .is_err());
}
