//! Read-only catalogue route; pagination never loads the legacy Journal.
use super::*;
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode;
use codeswitch_storage::ordinary_archive::{ArchiveCatalogQuery, ArchivePhase, ArchiveRecordRead};

fn query(
    request: &models::CatalogueRequest,
    available: &BTreeSet<String>,
) -> Result<ArchiveCatalogQuery> {
    let conversation_id = request.conversation_id.as_deref().map(uuid).transpose()?;
    let ids = request.project_ids.as_ref().map_or_else(
        || available.iter().collect::<Vec<_>>(),
        |ids| ids.iter().collect(),
    );
    if ids.len() > 64 {
        return Err("Select at most 64 projects".into());
    }
    let mut projects = BTreeSet::new();
    for id in ids {
        let parsed = uuid(id)?;
        if !available.contains(id) || !projects.insert(parsed) {
            return Err("Conversation catalogue project selection is invalid".into());
        }
    }
    let query = request
        .query
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if query.len() > 256 || query.chars().any(char::is_control) {
        return Err("Search conversation titles with up to 256 characters".into());
    }
    let limit = request.limit.unwrap_or(50);
    if !(1..=100).contains(&limit) {
        return Err("Conversation page size must be between 1 and 100".into());
    }
    Ok(ArchiveCatalogQuery {
        project_ids: projects.into_iter().collect(),
        query,
        provider: None,
        conversation_id,
        limit,
        cursor: request.cursor.clone(),
    })
}

pub(in crate::direct_chat) fn route(
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: &models::CatalogueRequest,
) -> Result<Option<models::Catalogue>> {
    let backend = Backend::from_runtime(runtime)?;
    let mode = backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())?;
    match mode {
        OrdinaryHistoryMode::Legacy => return Ok(None),
        OrdinaryHistoryMode::Frozen { .. } => status::require_legacy_startup(mode)?,
        OrdinaryHistoryMode::Activated { .. } => {}
    }
    read(&backend, request).map(Some)
}
fn read(backend: &Backend, request: &models::CatalogueRequest) -> Result<models::Catalogue> {
    let available = backend
        .service
        .project_catalog(&backend.session)
        .map_err(|e| e.to_string())?
        .projects
        .into_iter()
        .map(|p| p.id)
        .collect();
    let query = query(request, &available)?;
    if query.project_ids.is_empty() {
        if query.cursor.is_some() {
            return Err("Conversation catalogue changed. Refresh its first page.".into());
        }
        return Ok(models::Catalogue {
            conversations: vec![],
            next_cursor: None,
        });
    }
    let ArchiveRecordRead::Present(page) = backend
        .service
        .ordinary_history_catalog(&backend.session, &query)
        .map_err(|e| e.to_string())?
    else {
        return Err("Conversation catalogue needs recovery.".into());
    };
    let conversations = page
        .entries
        .into_iter()
        .map(|entry| {
            let record = entry.record;
            models::CatalogueSummary {
                id: record.conversation_id.to_string(),
                project_id: record.project_id.to_string(),
                title: record.catalog.title,
                updated_at: record.catalog.updated_at,
                provider: match record.catalog.provider {
                    ArchiveProvider::Codex => ChatProvider::Codex,
                    ArchiveProvider::Claude => ChatProvider::Claude,
                },
                phase: record.catalog.phase.map(|phase| match phase {
                    ArchivePhase::Queued => Phase::Queued,
                    ArchivePhase::Preparing => Phase::Preparing,
                    ArchivePhase::Running => Phase::Running,
                    ArchivePhase::Completed => Phase::Completed,
                    ArchivePhase::Failed => Phase::Failed,
                    ArchivePhase::Stopping => Phase::Stopping,
                    ArchivePhase::Stopped => Phase::Stopped,
                    ArchivePhase::Interrupted => Phase::Interrupted,
                }),
                needs_attention: record.catalog.needs_attention,
            }
        })
        .collect();
    Ok(models::Catalogue {
        conversations,
        next_cursor: page.next_cursor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> models::CatalogueRequest {
        models::CatalogueRequest {
            conversation_id: None,
            project_ids: None,
            query: None,
            cursor: None,
            limit: None,
        }
    }
    #[test]
    fn only_distinct_accessible_projects_enter_the_native_query() {
        let project = Uuid::new_v4().to_string();
        let available = BTreeSet::from([project.clone()]);
        let mut input = request();
        assert_eq!(
            query(&input, &available).unwrap().project_ids,
            vec![uuid(&project).unwrap()]
        );
        for selection in [
            vec![Uuid::new_v4().to_string()],
            vec![project.clone(), project],
            vec!["invalid".into()],
        ] {
            input.project_ids = Some(selection);
            assert!(query(&input, &available).is_err());
        }
        input.project_ids = Some(vec![]);
        assert!(query(&input, &available).unwrap().project_ids.is_empty());
    }
    #[test]
    fn query_keeps_the_exact_cursor_scope_and_bounded_page() {
        let mut input = request();
        input.query = Some("  Saved TITLE  ".into());
        input.cursor = Some("opaque original cursor".into());
        input.conversation_id = Some(Uuid::new_v4().to_string());
        input.limit = Some(17);
        let parsed = query(&input, &BTreeSet::new()).unwrap();
        assert_eq!(parsed.query, "saved title");
        assert_eq!(parsed.cursor, input.cursor);
        assert_eq!(parsed.limit, 17);
        assert_eq!(
            parsed.conversation_id.unwrap().to_string(),
            input.conversation_id.unwrap()
        );
        input.conversation_id = None;
        for limit in [0, 101] {
            input.limit = Some(limit);
            assert!(query(&input, &BTreeSet::new()).is_err());
        }
    }
}

#[cfg(test)]
#[path = "direct_chat_archive_catalogue_joined_tests.rs"]
mod joined_tests;
