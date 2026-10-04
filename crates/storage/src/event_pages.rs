//! Fixed global sequence boundaries for complete project event traversal.
//! Scope labels locate candidates; original attribution remains domain-owned.
use super::*;

#[derive(Debug, Clone)]
pub struct ProjectEventPage {
    pub events: Vec<EventRecord>,
    pub through_sequence: u64,
    pub next_sequence: u64,
    pub has_more: bool,
}
impl Store {
    /// Global immutable event insertion boundary. Capture under the caller's
    /// dispatch gate together with its lifecycle/source selection.
    pub fn event_sequence_watermark(&self) -> Result<u64> {
        let c = self.lock()?;
        let value: i64 = c.query_row("SELECT COALESCE(MAX(sequence),0) FROM events", [], |r| {
            r.get(0)
        })?;
        u64::try_from(value).map_err(|_| Error::IntegrityFailed)
    }

    /// Indexed keyset page at a previously frozen boundary. Later conversations
    /// cannot slip behind this cursor because sequence is an INTEGER PRIMARY
    /// KEY AUTOINCREMENT. Filtering occurs before LIMIT; gaps are expected.
    /// Empty stores use boundary zero. No global history-size limit is imposed.
    pub fn project_events_page(
        &self,
        project_id: &str,
        kind: &str,
        after_sequence: u64,
        through_sequence: u64,
        limit: usize,
    ) -> Result<ProjectEventPage> {
        validate_id(project_id)?;
        validate_id(kind)?;
        if limit == 0
            || limit > 128
            || after_sequence > through_sequence
            || through_sequence > i64::MAX as u64
        {
            return Err(Error::InvalidInput);
        }
        let c = self.lock()?;
        let mut statement = c.prepare("SELECT sequence,event_id,project_id,kind,payload_json,recorded_at FROM events INDEXED BY events_project_sequence WHERE project_id=?1 AND kind=?2 AND sequence>?3 AND sequence<=?4 ORDER BY sequence LIMIT ?5")?;
        let mut events = statement
            .query_map(
                params![
                    project_id,
                    kind,
                    after_sequence,
                    through_sequence,
                    limit + 1
                ],
                event_row,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let has_more = events.len() > limit;
        events.truncate(limit);
        Ok(ProjectEventPage {
            next_sequence: events.last().map_or(after_sequence, |event| event.sequence),
            events,
            through_sequence,
            has_more,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn frozen_project_kind_pages_include_all_original_conversations_and_exclude_later_events() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("pages.db"), &[70; 32]).unwrap();
        assert_eq!(store.event_sequence_watermark().unwrap(), 0);
        assert!(
            !store
                .project_events_page("p", "ordinary", 0, 0, 1)
                .unwrap()
                .has_more
        );
        for n in 0..260 {
            store
                .commit(
                    &format!("c{n}"),
                    0,
                    &format!("c{n}"),
                    &json!({}),
                    &[
                        NewEvent::new("other", "ordinary", json!({"n":n})),
                        NewEvent::new("p", "different", json!({"n":n})),
                        NewEvent::new(
                            "p",
                            "ordinary",
                            json!({"n":n,"conversationId":Uuid::new_v4()}),
                        ),
                    ],
                )
                .unwrap();
        }
        let through = store.event_sequence_watermark().unwrap();
        store
            .commit(
                "later",
                0,
                "later",
                &json!({}),
                &[NewEvent::new("p", "ordinary", json!({"late":true}))],
            )
            .unwrap();
        let mut after = 0;
        let mut found = Vec::new();
        loop {
            let page = store
                .project_events_page("p", "ordinary", after, through, 17)
                .unwrap();
            assert!(page.events.len() <= 17);
            after = page.next_sequence;
            found.extend(
                page.events
                    .into_iter()
                    .map(|e| e.payload["n"].as_u64().unwrap()),
            );
            if !page.has_more {
                break;
            }
        }
        assert_eq!(found, (0..260).collect::<Vec<_>>());
        assert_eq!(after, through);
        assert!(store
            .project_events_page("p", "ordinary", through + 1, through, 1)
            .is_err());
        assert!(store
            .project_events_page("p", "ordinary", 0, through, 129)
            .is_err());
    }
}
