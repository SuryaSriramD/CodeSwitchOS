//! Bounded file-operation candidates from their original command projections.
//! Native callers authenticate both originals before displaying any candidate.
use super::*;

#[derive(Clone, Debug)]
pub struct NativeFileEvidenceCandidate {
    pub event: EventRecord,
    pub command_id: String,
    pub projection_key: String,
}

const FIELDS: &str = "e.sequence,e.event_id,e.project_id,e.kind,e.payload_json,e.recorded_at,c.command_id,c.projection_key";
const JOIN: &str = "FROM events e
    JOIN data_inventory_records d ON d.record_kind='event' AND d.record_id=CAST(e.sequence AS TEXT)
    JOIN commands c ON c.command_id >= 'file-entry:' || json_extract(e.payload_json,'$.commandId') || ':'
        AND c.command_id < 'file-entry:' || json_extract(e.payload_json,'$.commandId') || ';'
        AND json_extract(c.result_json,'$.first_sequence')=e.sequence
        AND json_extract(c.result_json,'$.last_sequence')=e.sequence
    JOIN data_inventory_records original ON original.record_kind='command' AND original.record_id=c.command_id";
const SCOPE: &str = "e.kind='fileEntryOperation' AND e.schema_version=1 AND e.project_id=?1
    AND json_extract(c.projection_json,'$.format')=1
    AND json_extract(c.projection_json,'$.view.request.projectId')=?1
    AND json_extract(c.projection_json,'$.view.binding.projectId')=?1
    AND json_extract(c.projection_json,'$.view.request.commandId')=json_extract(e.payload_json,'$.commandId')
    AND json_extract(c.projection_json,'$.view.revision')=json_extract(e.payload_json,'$.revision')
    AND json_extract(d.ownership_json,'$.application')=0
    AND json_array_length(d.ownership_json,'$.projects')=1
    AND json_extract(d.ownership_json,'$.projects[0]')=?1
    AND json_extract(original.ownership_json,'$.application')=0
    AND json_array_length(original.ownership_json,'$.projects')=1
    AND json_extract(original.ownership_json,'$.projects[0]')=?1";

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
fn row(value: &rusqlite::Row<'_>) -> rusqlite::Result<NativeFileEvidenceCandidate> {
    for (column, bound) in [
        (1, 36),
        (2, 36),
        (3, 64),
        (4, 1024 * 1024),
        (5, 128),
        (6, 200),
        (7, 256),
    ] {
        if value.get_ref(column)?.as_str()?.len() > bound {
            return Err(rusqlite::Error::InvalidQuery);
        }
    }
    Ok(NativeFileEvidenceCandidate {
        event: event_row(value)?,
        command_id: evidence_read_budget::text(value, 6)?,
        projection_key: evidence_read_budget::text(value, 7)?,
    })
}
impl Store {
    /// Exact event selection for a native export adapter. The original command
    /// must be unique; ambiguous joins never silently choose a candidate.
    pub fn native_file_candidate_for_event(
        &self,
        project: &str,
        event: &str,
    ) -> Result<Option<NativeFileEvidenceCandidate>> {
        identifier(project)?;
        identifier(event)?;
        let sql = format!("SELECT {FIELDS} {JOIN} WHERE {SCOPE} AND e.event_id=?2 LIMIT 2");
        let connection = self.lock()?;
        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(params![project, event], row)?;
        let mut candidates = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        if candidates.len() > 1 {
            return Err(Error::IntegrityFailed);
        }
        Ok(candidates.pop())
    }
    /// Literal ASCII-case-insensitive substring search in recorded action,
    /// paths and detail. Scope precedes newest-first ordering and limit. No live
    /// filesystem read, inferred file contents or reconstructed event payload.
    pub fn search_native_file_candidates(
        &self,
        project: &str,
        query: &str,
        request: Option<&str>,
        phase: Option<&str>,
        limit: usize,
    ) -> Result<Vec<NativeFileEvidenceCandidate>> {
        self.search_native_file_candidates_in_dates(project, query, request, phase, limit, None)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn search_native_file_candidates_in_dates(
        &self,
        project: &str,
        query: &str,
        request: Option<&str>,
        phase: Option<&str>,
        limit: usize,
        recorded_dates: Option<&EvidenceSearchDates>,
    ) -> Result<Vec<NativeFileEvidenceCandidate>> {
        let dates = recorded_dates.cloned().unwrap_or_default();
        dates.validate()?;
        identifier(project)?;
        if query.len() > 4096
            || !(1..=21).contains(&limit)
            || phase.is_some_and(|v| {
                !["prepared", "running", "completed", "rejected", "unknown"].contains(&v)
            })
        {
            return Err(Error::InvalidInput);
        }
        if let Some(request) = request {
            identifier(request)?;
        }
        if query.trim().is_empty() {
            return Ok(vec![]);
        }
        let sql=format!("SELECT {FIELDS} {JOIN} WHERE {SCOPE}
            AND (?3 IS NULL OR json_extract(e.payload_json,'$.commandId')=?3)
            AND (?4 IS NULL OR json_extract(e.payload_json,'$.phase')=?4)
            AND (?6 IS NULL OR date(substr(e.recorded_at,1,19) || CASE WHEN substr(e.recorded_at,-1)='Z' THEN 'Z' ELSE substr(e.recorded_at,-6) END) >= ?6)
            AND (?7 IS NULL OR date(substr(e.recorded_at,1,19) || CASE WHEN substr(e.recorded_at,-1)='Z' THEN 'Z' ELSE substr(e.recorded_at,-6) END) <= ?7)
            AND (instr(lower(COALESCE(json_extract(c.projection_json,'$.view.request.operation.kind'),'')),lower(?2))>0
                OR instr(lower(COALESCE(json_extract(c.projection_json,'$.view.request.operation.path'),'')),lower(?2))>0
                OR instr(lower(COALESCE(json_extract(c.projection_json,'$.view.request.operation.destination'),'')),lower(?2))>0
                OR instr(lower(COALESCE(json_extract(c.projection_json,'$.view.detail'),'')),lower(?2))>0)
            ORDER BY e.sequence DESC LIMIT ?5");
        let connection = self.lock()?;
        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(
            params![
                project,
                query.trim(),
                request,
                phase,
                limit,
                dates.from,
                dates.through
            ],
            row,
        )?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Error::from)
    }

    pub fn read_native_file_candidate(
        &self,
        project: &str,
        event: &str,
        command: &str,
    ) -> Result<Option<NativeFileEvidenceCandidate>> {
        identifier(project)?;
        identifier(event)?;
        if command.len() > 200 || !command.starts_with("file-entry:") {
            return Err(Error::InvalidInput);
        }
        let sql =
            format!("SELECT {FIELDS} {JOIN} WHERE {SCOPE} AND e.event_id=?2 AND c.command_id=?3");
        self.lock()?
            .query_row(&sql, params![project, event, command], row)
            .optional()
            .map_err(Error::from)
    }
}

#[cfg(test)]
#[path = "native_file_search_tests.rs"]
mod tests;
