//! Fixed native check candidates. Original command, preparation, and result
//! authentication belong to the native caller before any candidate is exposed.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeCheckSearchOutcome {
    ExitZero,
    ExitNonzero,
    Interrupted,
    Unknown,
}
impl NativeCheckSearchOutcome {
    fn key(self) -> &'static str {
        match self {
            Self::ExitZero => "exitZero",
            Self::ExitNonzero => "exitNonzero",
            Self::Interrupted => "interrupted",
            Self::Unknown => "unknown",
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct NativeCheckSearchScope {
    pub recorded_dates: Option<EvidenceSearchDates>,
    pub batch_id: Option<String>,
    pub outcome: Option<NativeCheckSearchOutcome>,
}

const FIELDS: &str = "e.sequence,e.event_id,e.project_id,e.kind,e.payload_json,e.recorded_at";
// Both methods use the same fixed source and exclusive project attribution.
// A provider-reported check can never enter this native evidence domain.
const SCOPE: &str = "e.kind='integrationCheckProgress' AND e.schema_version=1
    AND e.project_id='integration-check:' || json_extract(e.payload_json,'$.request.commandId')
    AND json_extract(e.payload_json,'$.preparation.command.selection.expectedProjectId')=?2
    AND json_extract(e.payload_json,'$.phase')='observed'
    AND json_array_length(e.payload_json,'$.results')=1
    AND json_extract(d.ownership_json,'$.application')=0
    AND json_array_length(d.ownership_json,'$.projects')=1
    AND json_extract(d.ownership_json,'$.projects[0]')=?2";

fn identifier(value: &str) -> Result<()> {
    if Uuid::parse_str(value)
        .ok()
        .is_some_and(|id| !id.is_nil() && id.to_string() == value)
    {
        Ok(())
    } else {
        Err(Error::InvalidInput)
    }
}
fn checked_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<EventRecord> {
    // Bound each allocation before decoding untrusted retained JSON.
    for (column, limit) in [(1, 36), (2, 256), (3, 256), (4, 1024 * 1024), (5, 128)] {
        if row.get_ref(column)?.as_str()?.len() > limit {
            return Err(rusqlite::Error::InvalidQuery);
        }
    }
    event_row(row)
}
impl Store {
    /// Scope and attribution filter before ranking. This is candidate discovery,
    /// not an authenticated check receipt or authority to run another command.
    pub fn search_native_check_events(
        &self,
        project: &str,
        query: &str,
        scope: &NativeCheckSearchScope,
        limit: usize,
    ) -> Result<Vec<EventRecord>> {
        identifier(project)?;
        if query.len() > 4096 || !(1..=21).contains(&limit) {
            return Err(Error::InvalidInput);
        }
        if let Some(batch) = &scope.batch_id {
            identifier(batch)?;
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
        let sql = format!(
            "WITH ranked AS MATERIALIZED (
                SELECT e.sequence,bm25(event_search) AS score
                FROM event_search JOIN events e ON e.sequence=event_search.rowid
                JOIN data_inventory_records d ON d.record_kind='event' AND d.record_id=CAST(e.sequence AS TEXT)
                WHERE event_search MATCH ?1 AND {SCOPE}
                    AND event_search.project_id=e.project_id AND event_search.kind=e.kind
                    AND event_search.body=e.payload_json
                    AND (?3 IS NULL OR json_extract(e.payload_json,'$.request.commandId')=?3)
                    AND (?4 IS NULL OR json_extract(e.payload_json,'$.results[0].outcome')=?4)
                    AND (?6 IS NULL OR date(substr(e.recorded_at,1,19) || CASE WHEN substr(e.recorded_at,-1)='Z' THEN 'Z' ELSE substr(e.recorded_at,-6) END) >= ?6)
                    AND (?7 IS NULL OR date(substr(e.recorded_at,1,19) || CASE WHEN substr(e.recorded_at,-1)='Z' THEN 'Z' ELSE substr(e.recorded_at,-6) END) <= ?7)
                ORDER BY score,e.sequence DESC LIMIT ?5
            ) SELECT {FIELDS} FROM ranked JOIN events e ON e.sequence=ranked.sequence
            ORDER BY ranked.score,e.sequence DESC"
        );
        let c = self.lock()?;
        let mut statement = c.prepare(&sql)?;
        let rows = statement.query_map(
            params![
                literal,
                project,
                scope.batch_id,
                scope.outcome.map(|v| v.key()),
                limit,
                dates.from,
                dates.through
            ],
            checked_row,
        )?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Error::from)
    }

    /// One selected event only. The caller must join the original immutable
    /// command and native observation; absence never selects a newer check.
    pub fn read_native_check_candidate(
        &self,
        project: &str,
        batch: &str,
        event: &str,
    ) -> Result<Option<EventRecord>> {
        identifier(project)?;
        identifier(batch)?;
        identifier(event)?;
        let sql = format!(
            "SELECT {FIELDS} FROM events e
            JOIN data_inventory_records d ON d.record_kind='event' AND d.record_id=CAST(e.sequence AS TEXT)
            WHERE e.event_id=?1 AND {SCOPE} AND json_extract(e.payload_json,'$.request.commandId')=?3"
        );
        self.lock()?
            .query_row(&sql, params![event, project, batch], checked_row)
            .optional()
            .map_err(Error::from)
    }
}

#[cfg(test)]
#[path = "native_check_search_tests.rs"]
mod tests;
