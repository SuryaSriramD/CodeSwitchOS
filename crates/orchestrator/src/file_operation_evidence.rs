//! Exact historical file observations. This child can inspect original private
//! records but cannot obtain a filesystem adapter, writer, or replay permission.
use super::*;
use codeswitch_storage::{EventRecord, NativeFileEvidenceCandidate};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileEvidenceSearchRequest {
    pub recorded_dates: Option<codeswitch_storage::EvidenceSearchDates>,
    pub project_id: Uuid,
    pub query: String,
    pub request_id: Option<Uuid>,
    pub phase: Option<FileEntryPhase>,
    pub limit: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileEvidenceRef {
    pub format: u32,
    pub project_id: Uuid,
    pub request_id: Uuid,
    pub original_command_id: String,
    pub event_id: Uuid,
    pub event_sequence: u64,
    pub revision: u64,
    pub source_digest: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEvidenceObservation {
    pub reference: FileEvidenceRef,
    pub recorded_at: String,
    pub action: String,
    pub path: String,
    pub destination: Option<String>,
    pub working_copy_id: String,
    pub phase: FileEntryPhase,
    pub detail: Option<String>,
    /// The original observation's fence, never a claim about current ownership.
    pub originally_retained_write_fence: bool,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEvidenceSearchResult {
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub matches: Vec<FileEvidenceObservation>,
    pub has_more: bool,
    pub omissions: Vec<String>,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileEvidenceReadRequest {
    pub reference: FileEvidenceRef,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEvidenceReadResult {
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub observation: FileEvidenceObservation,
    pub omissions: Vec<String>,
    pub execution_available: bool,
}
fn omitted() -> Vec<String> {
    vec!["Only original project-attributed native Explorer operations are included. Provider-reported edits, editor saves and legacy records without authenticated ownership are omitted.".into(),
        "Search matches literal text in recorded paths, actions and details, with newest observations first. File contents and current filesystem state are not inspected. Historical completion does not release a present write fence.".into()]
}
fn action(operation: &FileEntryOperation) -> &'static str {
    match operation {
        FileEntryOperation::CreateFile { .. } => "createFile",
        FileEntryOperation::CreateDirectory { .. } => "createDirectory",
        FileEntryOperation::Rename { .. } => "rename",
        FileEntryOperation::Trash { .. } => "trash",
    }
}
fn phase(value: &FileEntryPhase) -> &'static str {
    match value {
        FileEntryPhase::Prepared => "prepared",
        FileEntryPhase::Running => "running",
        FileEntryPhase::Completed => "completed",
        FileEntryPhase::Rejected => "rejected",
        FileEntryPhase::Unknown => "unknown",
    }
}
fn require(condition: bool) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(invalid(
            "The original file evidence is unavailable or has changed.",
        ))
    }
}
fn scope(service: &CoordinatorService, session: &CoreSession, project: Uuid) -> Result<u64> {
    require(!project.is_nil())?;
    working_copy::check_session(service, session)?;
    require(
        service
            .project_catalog(session)?
            .projects
            .iter()
            .any(|saved| saved.id == project.to_string()),
    )?;
    Ok(crate::project_lifecycle::active_project_fence(&service.store, project)?.generation)
}
fn authenticate(
    service: &CoordinatorService,
    project: Uuid,
    candidate: &NativeFileEvidenceCandidate,
) -> Result<Record> {
    let (primary, located_project, request, revision) = parse_locator(&candidate.command_id)?;
    require(primary == candidate.projection_key && located_project == project)?;
    let record = original_record(service, &primary, &candidate.command_id, project)?;
    validate_request(&record.view.request)?;
    let proof = service
        .store
        .load_command_evidence(&primary, &candidate.command_id)
        .map_err(persist)?
        .ok_or_else(|| invalid("Original file evidence is missing."))?;
    let event = &candidate.event;
    require(
        record.view.request.command_id == request
            && record.view.revision == revision
            && event.project_id == project.to_string()
            && event.kind == "fileEntryOperation"
            && event.payload
                == serde_json::json!({"commandId":request,"revision":revision,"phase":record.view.phase,"writeFenceRetained":record.view.write_fence_retained})
            && proof.projection == serde_json::to_value(&record).map_err(persist)?
            && proof.events.as_slice() == std::slice::from_ref(event)
            && proof.result.first_sequence == Some(event.sequence)
            && proof.result.last_sequence == Some(event.sequence)
            && service
                .store
                .event_ownership(event.sequence)
                .map_err(persist)?
                == Some(InventoryOwnership::project(project.to_string())),
    )?;
    Ok(record)
}
fn reference(record: &Record, event: &EventRecord, command_id: &str) -> Result<FileEvidenceRef> {
    Ok(FileEvidenceRef {
        format: 1,
        project_id: record.view.request.project_id,
        request_id: record.view.request.command_id,
        original_command_id: command_id.into(),
        event_id: Uuid::parse_str(&event.id).map_err(persist)?,
        event_sequence: event.sequence,
        revision: record.view.revision,
        source_digest: digest(&(record, event))?,
    })
}
fn observation(
    record: Record,
    candidate: NativeFileEvidenceCandidate,
) -> Result<FileEvidenceObservation> {
    let reference = reference(&record, &candidate.event, &candidate.command_id)?;
    Ok(FileEvidenceObservation {
        reference,
        recorded_at: candidate.event.recorded_at,
        action: action(&record.view.request.operation).into(),
        path: record.view.request.operation.path().into(),
        destination: record
            .view
            .request
            .operation
            .destination()
            .map(str::to_owned),
        working_copy_id: record.view.binding.working_copy_id,
        phase: record.view.phase,
        detail: record.view.detail,
        originally_retained_write_fence: record.view.write_fence_retained,
        execution_available: false,
    })
}
/// Caller retains the Store dispatch gate and current project lifecycle through
/// its bounded export scan. This authenticates an exact original observation.
pub(crate) fn export_observation(
    service: &CoordinatorService,
    project: Uuid,
    event: &EventRecord,
) -> Result<FileEvidenceObservation> {
    let candidate = service
        .store
        .native_file_candidate_for_event(&project.to_string(), &event.id)
        .map_err(persist)?
        .ok_or_else(|| invalid("Original file export evidence is unavailable."))?;
    require(candidate.event == *event)?;
    observation(authenticate(service, project, &candidate)?, candidate)
}
impl CoordinatorService {
    pub fn search_file_evidence(
        &self,
        session: &CoreSession,
        request: &FileEvidenceSearchRequest,
    ) -> Result<FileEvidenceSearchResult> {
        require(
            request.query.len() <= 4096
                && (1..=20).contains(&request.limit)
                && !request.request_id.is_some_and(|id| id.is_nil()),
        )?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let lifecycle = scope(self, session, request.project_id)?;
        let rows = self
            .store
            .search_native_file_candidates_in_dates(
                &request.project_id.to_string(),
                &request.query,
                request.request_id.map(|id| id.to_string()).as_deref(),
                request.phase.as_ref().map(phase),
                request.limit + 1,
                request.recorded_dates.as_ref(),
            )
            .map_err(persist)?;
        let mut matches = Vec::with_capacity(rows.len());
        for candidate in rows {
            budget.check().map_err(persist)?;
            let original = authenticate(self, request.project_id, &candidate)?;
            if let Some(dates) = &request.recorded_dates {
                require(
                    dates
                        .contains(&candidate.event.recorded_at)
                        .map_err(persist)?,
                )?;
            }
            require(
                request
                    .request_id
                    .is_none_or(|id| id == original.view.request.command_id)
                    && request
                        .phase
                        .as_ref()
                        .is_none_or(|value| *value == original.view.phase),
            )?;
            matches.push(observation(original, candidate)?);
        }
        require(scope(self, session, request.project_id)? == lifecycle)?;
        budget.check().map_err(persist)?;
        let has_more = matches.len() > request.limit;
        matches.truncate(request.limit);
        Ok(FileEvidenceSearchResult {
            project_id: request.project_id,
            lifecycle_generation: lifecycle,
            matches,
            has_more,
            omissions: omitted(),
            execution_available: false,
        })
    }
    pub fn read_file_evidence(
        &self,
        session: &CoreSession,
        request: &FileEvidenceReadRequest,
    ) -> Result<FileEvidenceReadResult> {
        let selected = &request.reference;
        let project = validate_selected(selected)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let lifecycle = scope(self, session, selected.project_id)?;
        let observation = exact_observation_under_dispatch(self, selected)?;
        require(scope(self, session, project)? == lifecycle)?;
        budget.check().map_err(persist)?;
        Ok(FileEvidenceReadResult {
            project_id: project,
            lifecycle_generation: lifecycle,
            observation,
            omissions: omitted(),
            execution_available: false,
        })
    }
}

fn validate_selected(selected: &FileEvidenceRef) -> Result<Uuid> {
    require(selected.original_command_id.len() <= 200)?;
    let (_, project, original, revision) = parse_locator(&selected.original_command_id)?;
    require(
        selected.format == 1
            && selected.project_id == project
            && selected.request_id == original
            && selected.revision == revision
            && !selected.event_id.is_nil()
            && selected.event_sequence > 0
            && selected.source_digest.len() == 64
            && selected
                .source_digest
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
    )?;
    Ok(project)
}
/// Internal exact reader; caller holds its current project/Core dispatch gate.
pub(crate) fn exact_observation_under_dispatch(
    service: &CoordinatorService,
    selected: &FileEvidenceRef,
) -> Result<FileEvidenceObservation> {
    let project = validate_selected(selected)?;
    let candidate = service.store.read_native_file_candidate(&project.to_string(), &selected.event_id.to_string(), &selected.original_command_id).map_err(persist)?.ok_or_else(|| invalid("The selected file observation is unavailable. No later observation was substituted."))?;
    let original = authenticate(service, project, &candidate)?;
    let observation = observation(original, candidate)?;
    require(observation.reference == *selected)?;
    Ok(observation)
}
