//! Idempotent history migration. No historical team identity becomes authority.
use super::*;
pub(super) fn migrate_legacy_conversations(
    backend: &Backend,
    journal: &mut Journal,
) -> Result<bool> {
    let projects = backend
        .service
        .project_catalog(&backend.session)
        .map_err(|e| e.to_string())?;
    let mut changed = false;
    for project in projects.projects {
        let history = backend
            .service
            .legacy_conversation_history(&backend.session, uuid(&project.id)?)
            .map_err(|e| e.to_string())?;
        for saved in history {
            let id = saved.conversation_id.to_string();
            if journal.conversations.iter().any(|c| c.id == id) {
                continue;
            }
            if journal.conversations.len() >= 128 {
                return Err("Conversation history needs archival before more legacy conversations can be imported. Original history is preserved.".into());
            }
            journal.conversations.push(Conversation {
                id,
                project_id: project.id.clone(),
                title: saved.title.clone(),
                updated_at: 0,
                turns: vec![],
                provider: ChatProvider::Codex,
                settings: ModelSettings::default(),
                native_session: None,
                working_copy: None,
                working_copy_root: None,
                checkpoint: None,
                legacy_history: Some(saved),
            });
            changed = true;
        }
    }
    Ok(changed)
}
