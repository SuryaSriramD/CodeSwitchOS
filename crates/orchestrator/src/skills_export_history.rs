//! Bounded discovery through the existing event index. These pages locate
//! authenticated receipts only; neither an empty page nor a cursor proves that
//! an original never existed, and no live chooser/writer is reconstructed.
use super::*;
use crate::project_lifecycle::{project_lifecycle_snapshot, ProjectLifecycleState};

const PAGE_CANDIDATES: usize = 8;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillSaveHistoryCursor {
    pub project_id: Uuid,
    pub after_sequence: String,
    pub through_sequence: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillSaveHistoryRequest {
    pub project_id: Uuid,
    pub cursor: Option<SkillSaveHistoryCursor>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSaveHistoryEntry {
    pub event_sequence: String,
    pub receipt: Option<SkillSaveStatus>,
    pub unavailable: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSaveHistoryPage {
    pub project_id: Uuid,
    pub through_sequence: String,
    pub next_cursor: Option<SkillSaveHistoryCursor>,
    pub entries: Vec<SkillSaveHistoryEntry>,
    /// The event index is not a complete retained-original census. Entirely
    /// missing event families cannot be discovered by this read-only path.
    pub complete: bool,
    pub execution_available: bool,
}
fn number(value: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|n| *n <= i64::MAX as u64 && n.to_string() == value)
        .ok_or_else(invalid)
}
#[derive(PartialEq)]
struct Scope {
    core: Vec<ProjectionGuard>,
    catalog_revision: u64,
    project_revision: u64,
    project: serde_json::Value,
    lifecycle: (u64, ProjectLifecycleState, u64),
}
fn scope(service: &CoordinatorService, session: &CoreSession, project: Uuid) -> Result<Scope> {
    let core = registered(service, session, project)?;
    let catalog = service.project_catalog(session)?;
    let exact = catalog
        .projects
        .iter()
        .find(|p| p.id == project.to_string())
        .ok_or_else(invalid)?;
    let lifecycle = project_lifecycle_snapshot(&service.store, project)?;
    Ok(Scope {
        core,
        catalog_revision: catalog.revision,
        project_revision: catalog.project_revision,
        project: serde_json::to_value(exact).map_err(persist)?,
        // Receipt metadata is permitted on Deleting/Deleted. Damaged lifecycle
        // is an error; these states never permit a blob or exported-file read.
        lifecycle: (
            lifecycle.generation,
            lifecycle.state,
            lifecycle.projection_guard.expected_revision,
        ),
    })
}
impl CoordinatorService {
    pub fn skill_save_history(
        &self,
        session: &CoreSession,
        request: &SkillSaveHistoryRequest,
    ) -> Result<SkillSaveHistoryPage> {
        if request.project_id.is_nil() {
            return Err(invalid());
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let before = scope(self, session, request.project_id)?;
        let (after, through) = match &request.cursor {
            None => (0, self.store.event_sequence_watermark().map_err(persist)?),
            Some(cursor) if cursor.project_id == request.project_id => {
                let after = number(&cursor.after_sequence)?;
                let through = number(&cursor.through_sequence)?;
                if after >= through
                    || through > self.store.event_sequence_watermark().map_err(persist)?
                {
                    return Err(invalid());
                }
                (after, through)
            }
            _ => return Err(invalid()),
        };
        // Limit is on examined project events, not only successful Skills
        // matches. Empty pages may advance. No page reparses the whole journal.
        let page = self
            .store
            .project_events_page(
                &request.project_id.to_string(),
                "projectSkillsExportV1",
                after,
                through,
                PAGE_CANDIDATES,
            )
            .map_err(persist)?;
        let mut entries = Vec::new();
        for event in &page.events {
            let entry = match journal::read_event(&self.store, &gate, request.project_id, event) {
                Ok((revision, latest)) => {
                    if revision != 1 {
                        continue;
                    }
                    checked_status(&latest).ok()
                }
                Err(_) => None,
            };
            entries.push(SkillSaveHistoryEntry {
                event_sequence: event.sequence.to_string(),
                unavailable: entry.is_none(),
                receipt: entry,
            });
        }
        if scope(self, session, request.project_id)? != before {
            return Err(invalid());
        }
        budget.check().map_err(persist)?;
        Ok(SkillSaveHistoryPage {
            project_id: request.project_id,
            through_sequence: through.to_string(),
            next_cursor: page.has_more.then(|| SkillSaveHistoryCursor {
                project_id: request.project_id,
                after_sequence: page.next_sequence.to_string(),
                through_sequence: through.to_string(),
            }),
            entries,
            complete: false,
            execution_available: false,
        })
    }
}

impl CoordinatorService {
    /// Historical metadata only. In particular this does not obtain a live
    /// registry entry, chooser permit, BlobStore or output descriptor.
    pub fn inspect_skill_save_history(
        &self,
        session: &CoreSession,
        request: &SkillSaveRequest,
    ) -> Result<Option<SkillSaveStatus>> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let before = scope(self, session, request.scope.expected_project_id)?;
        let value = journal::read(&self.store, &gate, request)?
            .as_ref()
            .map(checked_status)
            .transpose()?;
        if scope(self, session, request.scope.expected_project_id)? != before {
            return Err(invalid());
        }
        budget.check().map_err(persist)?;
        Ok(value)
    }
}

// Pure data projection; production callers authenticate the record first. No
// writer/preparation or other live capability is returned by this helper.
pub(super) fn checked_status(record: &Record) -> Result<SkillSaveStatus> {
    let value = status(record);
    let bytes = serde_json::to_vec(&value).map_err(persist)?;
    if bytes.len() > 64 * 1024 {
        return Err(invalid());
    }
    codeswitch_storage::screen_bytes(&bytes).map_err(persist)?;
    Ok(value)
}
