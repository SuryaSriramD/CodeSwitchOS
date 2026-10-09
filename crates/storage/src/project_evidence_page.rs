//! Fixed native-evidence families at a frozen event watermark. Candidates still
//! require their domain's original-command authentication before export.
use super::*;

const KINDS: [&str; 4] = [
    "ordinaryChatEvidence",
    "nativeProcessEvidence",
    "fileEntryOperation",
    "integrationCheckProgress",
];
const EXTENDED_KINDS: [&str; 5] = [
    "ordinaryChatEvidence",
    "nativeProcessEvidence",
    "fileEntryOperation",
    "integrationCheckProgress",
    "learningProposalStaged",
];
impl Store {
    /// Four bounded indexed scans, merged by immutable global sequence. Every
    /// branch scopes ownership before its limit. No current projection or full
    /// legacy journal is loaded to manufacture a paged result.
    pub fn project_evidence_events_page(
        &self,
        project: &str,
        after: u64,
        through: u64,
        limit: usize,
    ) -> Result<ProjectEventPage> {
        self.project_evidence_page_kinds(project, after, through, limit, &KINDS)
    }
    /// Version 3 adds original user-staged learning proposals. Earlier preview
    /// owners continue using their original four-family scan above.
    pub fn project_evidence_events_page_v3(
        &self,
        project: &str,
        after: u64,
        through: u64,
        limit: usize,
    ) -> Result<ProjectEventPage> {
        self.project_evidence_page_kinds(project, after, through, limit, &EXTENDED_KINDS)
    }
    fn project_evidence_page_kinds(
        &self,
        project: &str,
        after: u64,
        through: u64,
        limit: usize,
        kinds: &[&str],
    ) -> Result<ProjectEventPage> {
        if !Uuid::parse_str(project)
            .ok()
            .is_some_and(|id| !id.is_nil() && id.to_string() == project)
            || !(1..=8).contains(&limit)
            || after > through
            || through > i64::MAX as u64
        {
            return Err(Error::InvalidInput);
        }
        let connection = self.lock()?;
        let mut selected = Vec::with_capacity(kinds.len() * (limit + 1));
        for kind in kinds {
            let mut statement = connection.prepare(
                "SELECT e.sequence,e.event_id,e.project_id,e.kind,e.payload_json,e.recorded_at
                 FROM events e INDEXED BY events_kind_sequence
                 JOIN data_inventory_records d ON d.record_kind='event' AND d.record_id=CAST(e.sequence AS TEXT)
                 WHERE e.kind=?1 AND e.schema_version=1 AND e.sequence>?2 AND e.sequence<=?3
                   AND json_extract(d.ownership_json,'$.application')=0
                   AND json_array_length(d.ownership_json,'$.projects')=1
                   AND json_extract(d.ownership_json,'$.projects[0]')=?4
                   AND ((?1 NOT IN ('integrationCheckProgress','learningProposalStaged') AND e.project_id=?4)
                     OR (?1='integrationCheckProgress'
                       AND json_extract(e.payload_json,'$.phase')='observed'
                       AND json_array_length(e.payload_json,'$.results')=1
                       AND json_extract(e.payload_json,'$.preparation.command.selection.expectedProjectId')=?4
                       AND e.project_id='integration-check:' || json_extract(e.payload_json,'$.request.commandId'))
                     OR (?1='learningProposalStaged'
                       AND json_extract(e.payload_json,'$.request.reference.projectId')=?4
                       AND e.project_id='learning-proposal:' || ?4 || ':' || json_extract(e.payload_json,'$.request.reference.proposalId')))
                 ORDER BY e.sequence LIMIT ?5"
            )?;
            let rows =
                statement.query_map(params![kind, after, through, project, limit + 1], |row| {
                    for (column, max) in
                        [(1, 36), (2, 256), (3, 64), (4, 2 * 1024 * 1024), (5, 128)]
                    {
                        if row.get_ref(column)?.as_str()?.len() > max {
                            return Err(rusqlite::Error::InvalidQuery);
                        }
                    }
                    event_row(row)
                })?;
            selected.extend(rows.collect::<std::result::Result<Vec<_>, _>>()?);
        }
        selected.sort_by_key(|row| row.sequence);
        let has_more = selected.len() > limit;
        selected.truncate(limit);
        let next_sequence = if has_more {
            selected.last().ok_or(Error::IntegrityFailed)?.sequence
        } else {
            through
        };
        Ok(ProjectEventPage {
            events: selected,
            through_sequence: through,
            next_sequence,
            has_more,
        })
    }
}

#[cfg(test)]
#[path = "project_evidence_page_tests.rs"]
mod tests;
