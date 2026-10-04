//! Scoped ordinary evidence search over the existing encrypted FTS index.
//! Candidate scope is applied before ranking/limiting, never as a top-N filter.
use super::*;

#[derive(Clone, Debug, Default)]
pub struct EventSearchScope {
    pub conversation_id: Option<String>,
    pub provider: Option<String>,
    pub data_kind: Option<String>,
}
impl Store {
    /// Inventory ownership here narrows candidates; callers must still
    /// authenticate each returned record's original attribution and receipt.
    /// JSON field paths are fixed native schema paths, never caller SQL.
    pub fn search_scoped_events(
        &self,
        project_id: &str,
        kind: &str,
        query: &str,
        scope: &EventSearchScope,
        limit: usize,
    ) -> Result<Vec<EventRecord>> {
        validate_id(project_id)?;
        validate_id(kind)?;
        if query.len() > 4096 || limit == 0 || limit > 128 {
            return Err(Error::InvalidInput);
        }
        for value in [&scope.conversation_id, &scope.provider, &scope.data_kind]
            .into_iter()
            .flatten()
        {
            validate_id(value)?;
        }
        let literal_query = query
            .split_whitespace()
            .map(|word| format!("\"{}\"", word.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND ");
        if literal_query.is_empty() {
            return Ok(vec![]);
        }
        let c = self.lock()?;
        let mut statement = c.prepare(
            "WITH ranked AS MATERIALIZED (
                SELECT e.sequence, bm25(event_search) AS score
                FROM event_search JOIN events e ON e.sequence=event_search.rowid
                JOIN data_inventory_records d ON d.record_kind='event' AND d.record_id=CAST(e.sequence AS TEXT)
                WHERE event_search MATCH ?1 AND e.project_id=?2 AND e.kind=?3
                    AND event_search.project_id=e.project_id AND event_search.kind=e.kind
                    AND event_search.body=e.payload_json
                    AND json_extract(e.payload_json,'$.identity.projectId')=?2
                    AND (?4 IS NULL OR json_extract(e.payload_json,'$.identity.conversationId')=?4)
                    AND (?5 IS NULL OR json_extract(e.payload_json,'$.identity.provider')=?5)
                    AND (?6 IS NULL OR json_extract(e.payload_json,'$.data.kind')=?6)
                    AND json_extract(d.ownership_json,'$.application')=0
                    AND json_array_length(d.ownership_json,'$.projects')=1
                    AND json_extract(d.ownership_json,'$.projects[0]')=?2
                ORDER BY score,e.sequence DESC LIMIT ?7
            )
            SELECT e.sequence,e.event_id,e.project_id,e.kind,e.payload_json,e.recorded_at
            FROM ranked JOIN events e ON e.sequence=ranked.sequence
            ORDER BY ranked.score,e.sequence DESC"
        )?;
        let rows = statement.query_map(
            params![
                literal_query,
                project_id,
                kind,
                scope.conversation_id,
                scope.provider,
                scope.data_kind,
                limit
            ],
            event_row,
        )?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Error::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn all_scope_filters_apply_before_top_ranked_limit() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("search.db"), &[68; 32]).unwrap();
        let project = Uuid::new_v4().to_string();
        let foreign = Uuid::new_v4().to_string();
        let conversation = Uuid::new_v4().to_string();
        let other_conversation = Uuid::new_v4().to_string();
        let wanted = NewEvent::new(
            &project,
            "ordinaryChatEvidence",
            json!({"identity":{"projectId":project,"conversationId":conversation,"provider":"claude"},"data":{"kind":"assistantMessage","text":"needle with deliberately more unrelated words than competing candidates"}}),
        );
        store
            .commit_with_inventory(
                "wanted",
                0,
                "wanted",
                &json!({}),
                &[wanted],
                &[],
                &[],
                &CommitInventory::project(&project, 1),
            )
            .unwrap();
        for (index, (owner, chat, provider, kind)) in [
            (&foreign, &conversation, "claude", "assistantMessage"),
            (&project, &other_conversation, "claude", "assistantMessage"),
            (&project, &conversation, "codex", "assistantMessage"),
            (&project, &conversation, "claude", "userMessage"),
        ]
        .into_iter()
        .enumerate()
        {
            let event = NewEvent::new(
                owner,
                "ordinaryChatEvidence",
                json!({"identity":{"projectId":owner,"conversationId":chat,"provider":provider},"data":{"kind":kind,"text":"needle"}}),
            );
            store
                .commit_with_inventory(
                    &format!("decoy-{index}"),
                    0,
                    &format!("decoy-{index}"),
                    &json!({}),
                    &[event],
                    &[],
                    &[],
                    &CommitInventory::project(owner, 1),
                )
                .unwrap();
        }
        let scope = EventSearchScope {
            conversation_id: Some(conversation),
            provider: Some("claude".into()),
            data_kind: Some("assistantMessage".into()),
        };
        let hits = store
            .search_scoped_events(&project, "ordinaryChatEvidence", "needle", &scope, 1)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].sequence, 1);
        assert!(store
            .search_scoped_events(
                &project,
                "ordinaryChatEvidence",
                "needle OR secret",
                &scope,
                1
            )
            .unwrap()
            .is_empty());
        assert!(store
            .search_scoped_events(&project, "ordinaryChatEvidence", "needle", &scope, 0)
            .is_err());
    }
}
