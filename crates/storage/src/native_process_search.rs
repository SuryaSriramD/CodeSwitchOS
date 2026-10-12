//! Native process batches use their own receipt identities, never chat identities.
//! This selects candidates only; the coordinator authenticates original receipts.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeProcessEventRole {
    Intent,
    Observation,
}
#[derive(Clone, Debug, Default)]
pub struct NativeProcessEventSearchScope {
    pub recorded_dates: Option<EvidenceSearchDates>,
    pub process_run_id: Option<String>,
    pub role: Option<NativeProcessEventRole>,
}

impl Store {
    /// Project, run, role and exclusive project attribution precede BM25/top-N.
    /// All JSON paths are fixed native schema paths. No caller SQL is accepted.
    pub fn search_native_process_events(
        &self,
        project_id: &str,
        query: &str,
        scope: &NativeProcessEventSearchScope,
        limit: usize,
    ) -> Result<Vec<EventRecord>> {
        validate_id(project_id)?;
        if query.len() > 4096 || !(1..=128).contains(&limit) {
            return Err(Error::InvalidInput);
        }
        if let Some(run) = &scope.process_run_id {
            validate_id(run)?;
        }
        let dates = scope.recorded_dates.as_ref().cloned().unwrap_or_default();
        dates.validate()?;
        let literal = query
            .split_whitespace()
            .map(|word| format!("\"{}\"", word.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND ");
        if literal.is_empty() {
            return Ok(vec![]);
        }
        let role = scope.role.map(|role| match role {
            NativeProcessEventRole::Intent => "intent",
            NativeProcessEventRole::Observation => "observation",
        });
        let c = self.lock()?;
        let mut statement = c.prepare(
            "WITH ranked AS MATERIALIZED (
                SELECT e.sequence, bm25(event_search) AS score
                FROM event_search JOIN events e ON e.sequence=event_search.rowid
                JOIN data_inventory_records d ON d.record_kind='event' AND d.record_id=CAST(e.sequence AS TEXT)
                WHERE event_search MATCH ?1 AND e.project_id=?2 AND e.kind='nativeProcessEvidence'
                    AND event_search.project_id=e.project_id AND event_search.kind=e.kind
                    AND event_search.body=e.payload_json
                    AND json_extract(e.payload_json,'$.receipt.projectId')=?2
                    AND (?3 IS NULL OR json_extract(e.payload_json,'$.receipt.processRunId')=?3)
                    AND (
                        ((?4 IS NULL OR ?4='intent') AND json_type(e.payload_json,'$.intent')='object' AND json_type(e.payload_json,'$.observation')='null')
                        OR ((?4 IS NULL OR ?4='observation') AND json_type(e.payload_json,'$.intent')='null' AND json_type(e.payload_json,'$.observation')='object')
                    )
                    AND json_extract(d.ownership_json,'$.application')=0
                    AND json_array_length(d.ownership_json,'$.projects')=1
                    AND json_extract(d.ownership_json,'$.projects[0]')=?2
                    AND (?6 IS NULL OR date(substr(e.recorded_at,1,19) || CASE WHEN substr(e.recorded_at,-1)='Z' THEN 'Z' ELSE substr(e.recorded_at,-6) END) >= ?6)
                    AND (?7 IS NULL OR date(substr(e.recorded_at,1,19) || CASE WHEN substr(e.recorded_at,-1)='Z' THEN 'Z' ELSE substr(e.recorded_at,-6) END) <= ?7)
                ORDER BY score,e.sequence DESC LIMIT ?5
            )
            SELECT e.sequence,e.event_id,e.project_id,e.kind,e.payload_json,e.recorded_at
            FROM ranked JOIN events e ON e.sequence=ranked.sequence
            ORDER BY ranked.score,e.sequence DESC",
        )?;
        let rows = statement.query_map(
            params![
                literal,
                project_id,
                scope.process_run_id,
                role,
                limit,
                dates.from,
                dates.through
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

    fn append(
        store: &Store,
        project: &str,
        kind: &str,
        payload: Value,
        owner: Option<&str>,
    ) -> u64 {
        let id = Uuid::new_v4().to_string();
        let event = NewEvent::new(project, kind, payload);
        let result = match owner {
            Some(owner) => store.commit_with_inventory(
                &id,
                0,
                &id,
                &json!({}),
                &[event],
                &[],
                &[],
                &CommitInventory::project(owner, 1),
            ),
            None => store.commit(&id, 0, &id, &json!({}), &[event]),
        }
        .unwrap();
        result.first_sequence.unwrap()
    }
    fn batch(project: &str, run: &str, role: NativeProcessEventRole, text: &str) -> Value {
        let mut value = json!({"receipt":{"projectId":project,"processRunId":run},"intent":null,"observation":null});
        value[match role {
            NativeProcessEventRole::Intent => "intent",
            NativeProcessEventRole::Observation => "observation",
        }] = json!({"text":text});
        value
    }
    #[test]
    fn native_identity_role_and_ownership_filters_precede_ranking() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("search.db"), &[74; 32]).unwrap();
        let project = Uuid::new_v4().to_string();
        let foreign = Uuid::new_v4().to_string();
        let run = Uuid::new_v4().to_string();
        let other_run = Uuid::new_v4().to_string();
        let wanted = append(
            &store,
            &project,
            "nativeProcessEvidence",
            batch(
                &project,
                &run,
                NativeProcessEventRole::Observation,
                "needle with many unrelated words to rank below short decoys",
            ),
            Some(&project),
        );
        for (event_project, receipt_project, owner, kind, candidate_run, role) in [
            (
                &foreign,
                &foreign,
                Some(foreign.as_str()),
                "nativeProcessEvidence",
                &run,
                NativeProcessEventRole::Observation,
            ),
            (
                &project,
                &foreign,
                Some(project.as_str()),
                "nativeProcessEvidence",
                &run,
                NativeProcessEventRole::Observation,
            ),
            (
                &project,
                &project,
                Some(foreign.as_str()),
                "nativeProcessEvidence",
                &run,
                NativeProcessEventRole::Observation,
            ),
            (
                &project,
                &project,
                None,
                "nativeProcessEvidence",
                &run,
                NativeProcessEventRole::Observation,
            ),
            (
                &project,
                &project,
                Some(project.as_str()),
                "ordinaryChatEvidence",
                &run,
                NativeProcessEventRole::Observation,
            ),
            (
                &project,
                &project,
                Some(project.as_str()),
                "nativeProcessEvidence",
                &other_run,
                NativeProcessEventRole::Observation,
            ),
            (
                &project,
                &project,
                Some(project.as_str()),
                "nativeProcessEvidence",
                &run,
                NativeProcessEventRole::Intent,
            ),
        ] {
            append(
                &store,
                event_project,
                kind,
                batch(receipt_project, candidate_run, role, "needle"),
                owner,
            );
        }
        let scope = NativeProcessEventSearchScope {
            recorded_dates: None,
            process_run_id: Some(run),
            role: Some(NativeProcessEventRole::Observation),
        };
        let rows = store
            .search_native_process_events(&project, "needle", &scope, 1)
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].sequence, wanted);
        assert!(store
            .search_native_process_events(&project, "needle OR secret", &scope, 1)
            .unwrap()
            .is_empty());
        assert!(store
            .search_native_process_events(&project, "needle", &scope, 0)
            .is_err());
        assert!(store
            .search_native_process_events(&project, &"x".repeat(4097), &scope, 1)
            .is_err());
    }
    #[test]
    fn native_role_requires_exactly_one_payload_and_stale_index_is_excluded() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("search.db"), &[75; 32]).unwrap();
        let project = Uuid::new_v4().to_string();
        let run = Uuid::new_v4().to_string();
        let valid = batch(&project, &run, NativeProcessEventRole::Intent, "needle");
        let stale = append(
            &store,
            &project,
            "nativeProcessEvidence",
            valid.clone(),
            Some(&project),
        );
        let mut both = valid.clone();
        both["observation"] = json!({"text":"needle"});
        append(
            &store,
            &project,
            "nativeProcessEvidence",
            both,
            Some(&project),
        );
        let mut neither = valid;
        neither["intent"] = Value::Null;
        append(
            &store,
            &project,
            "nativeProcessEvidence",
            neither,
            Some(&project),
        );
        store
            .lock()
            .unwrap()
            .execute(
                "UPDATE event_search SET body='needle stale' WHERE rowid=?1",
                params![stale],
            )
            .unwrap();
        assert!(store
            .search_native_process_events(
                &project,
                "needle",
                &NativeProcessEventSearchScope::default(),
                20
            )
            .unwrap()
            .is_empty());
    }
    #[test]
    fn utc_recording_dates_filter_candidates_before_top_one_ranking() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("dated.db"), &[75; 32]).unwrap();
        let project = Uuid::new_v4().to_string();
        let run = Uuid::new_v4().to_string();
        let first = append(
            &store,
            &project,
            "nativeProcessEvidence",
            batch(
                &project,
                &run,
                NativeProcessEventRole::Observation,
                "needle with many unrelated terms",
            ),
            Some(&project),
        );
        let decoy = append(
            &store,
            &project,
            "nativeProcessEvidence",
            batch(
                &project,
                &run,
                NativeProcessEventRole::Observation,
                "needle",
            ),
            Some(&project),
        );
        // Candidate-only timestamp fixtures are never authenticated originals.
        store
            .lock()
            .unwrap()
            .execute(
                "UPDATE events SET recorded_at='2026-10-12T23:59:59.999999999Z' WHERE sequence=?1",
                [first],
            )
            .unwrap();
        store
            .lock()
            .unwrap()
            .execute(
                "UPDATE events SET recorded_at='2026-10-13T00:00:00Z' WHERE sequence=?1",
                [decoy],
            )
            .unwrap();
        let mut scope = NativeProcessEventSearchScope {
            recorded_dates: Some(EvidenceSearchDates {
                from: Some("2026-10-12".into()),
                through: Some("2026-10-12".into()),
            }),
            ..Default::default()
        };
        let found = store
            .search_native_process_events(&project, "needle", &scope, 1)
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].sequence, first);
        scope.recorded_dates.as_mut().unwrap().from = Some("2026-02-29".into());
        assert!(store
            .search_native_process_events(&project, "needle", &scope, 1)
            .is_err());
    }
}
