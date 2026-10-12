//! Search and inspect original native integration-check observations. Provider
//! claims and current check heads are never substitutes for the selected source.
use crate::{
    execution::CoreSession,
    integration_checks::{
        self, CheckCommandOutcome, IntegrationCheckPhase, IntegrationCheckRecord,
        IntegrationCheckResult,
    },
    project_lifecycle::active_project_fence,
    service::CoordinatorService,
    working_copy, Error, Result,
};
use codeswitch_storage::{
    EventRecord, InventoryOwnership, NativeCheckSearchOutcome, NativeCheckSearchScope,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeCheckEvidenceSearchRequest {
    pub recorded_dates: Option<codeswitch_storage::EvidenceSearchDates>,
    pub project_id: Uuid,
    pub query: String,
    pub batch_id: Option<Uuid>,
    pub outcome: Option<CheckCommandOutcome>,
    pub limit: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeCheckEvidenceRef {
    pub format: u32,
    pub project_id: Uuid,
    pub batch_id: Uuid,
    pub command_id: String,
    pub event_id: Uuid,
    pub event_sequence: u64,
    pub revision: u64,
    pub source_digest: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeCheckEvidenceSearchHit {
    pub reference: NativeCheckEvidenceRef,
    pub recorded_at: String,
    pub title: String,
    pub preview: String,
    pub preview_truncated: bool,
    pub outcome: CheckCommandOutcome,
    pub synthetic_runtime: bool,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeCheckEvidenceSearchResult {
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub matches: Vec<NativeCheckEvidenceSearchHit>,
    pub has_more: bool,
    pub omissions: Vec<String>,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeCheckEvidenceReadRequest {
    pub reference: NativeCheckEvidenceRef,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeCheckEvidenceReadResult {
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub reference: NativeCheckEvidenceRef,
    pub recorded_at: String,
    pub title: String,
    pub purpose: String,
    pub program: String,
    pub arguments: Vec<String>,
    pub relative_cwd: String,
    pub check_id: Uuid,
    pub definition_revision: u64,
    pub definition_digest: String,
    pub runtime_id: Uuid,
    pub runtime_digest: String,
    pub synthetic_runtime: bool,
    pub result: IntegrationCheckResult,
    pub omissions: Vec<String>,
    pub execution_available: bool,
}

fn unavailable() -> Error {
    Error::Permission("The original native check evidence is unavailable or has changed.".into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn require(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(unavailable())
    }
}
fn within(start: Instant) -> Result<()> {
    require(start.elapsed() <= Duration::from_secs(5))
}
fn command(batch: Uuid, revision: u64) -> String {
    format!("integration-check:{batch}:{revision:03}")
}
fn reference(
    project: Uuid,
    record: &IntegrationCheckRecord,
    row: &EventRecord,
) -> Result<NativeCheckEvidenceRef> {
    Ok(NativeCheckEvidenceRef {
        format: 1,
        project_id: project,
        batch_id: record.request.command_id,
        command_id: command(record.request.command_id, record.revision),
        event_id: Uuid::parse_str(&row.id).map_err(persist)?,
        event_sequence: row.sequence,
        revision: record.revision,
        source_digest: format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(row).map_err(persist)?)
        ),
    })
}
fn valid(reference: &NativeCheckEvidenceRef) -> Result<()> {
    require(
        reference.format == 1
            && !reference.project_id.is_nil()
            && !reference.batch_id.is_nil()
            && !reference.event_id.is_nil()
            && reference.event_sequence > 0
            && (1..=68).contains(&reference.revision)
            && reference.command_id == command(reference.batch_id, reference.revision)
            && reference.source_digest.len() == 64
            && reference
                .source_digest
                .bytes()
                .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v)),
    )
}
fn authenticate(
    service: &CoordinatorService,
    project: Uuid,
    row: &EventRecord,
) -> Result<IntegrationCheckRecord> {
    let candidate: IntegrationCheckRecord =
        serde_json::from_value(row.payload.clone()).map_err(persist)?;
    require(
        candidate.preparation.command.selection.expected_project_id == project
            && candidate.phase == IntegrationCheckPhase::Observed
            && candidate.results.len() == 1,
    )?;
    let original = integration_checks::authenticated_observation(
        &service.store,
        candidate.request.command_id,
        0,
    )?
    .ok_or_else(unavailable)?;
    let record = original.record();
    let observed = &record.results[0];
    require(match observed.outcome {
        CheckCommandOutcome::ExitZero => {
            observed.reason == Some(codeswitch_runner::StopReason::ProcessExited)
                && observed.signal.is_none()
                && observed.exit_code == Some(0)
        }
        CheckCommandOutcome::ExitNonzero => {
            observed.reason == Some(codeswitch_runner::StopReason::ProcessExited)
                && observed.signal.is_none()
                && observed.exit_code.is_some_and(|code| code > 0)
        }
        CheckCommandOutcome::Interrupted | CheckCommandOutcome::Unknown => true,
    })?;
    let proof = original.proof();
    let owner = InventoryOwnership::project(project.to_string());
    let attributed = service
        .store
        .authenticated_command_projection(
            &format!("integration.check.batch.v1.{}", record.request.command_id),
            &command(record.request.command_id, record.revision),
        )
        .map_err(persist)?
        .ok_or_else(unavailable)?;
    require(
        serde_json::to_value(record).map_err(persist)? == row.payload
            && proof.events.first() == Some(row)
            && proof.projection == row.payload
            && proof.result == attributed.result
            && attributed.projection == row.payload
            && attributed.ownership == owner
            && service
                .store
                .event_ownership(row.sequence)
                .map_err(persist)?
                == Some(owner),
    )?;
    Ok(record.clone())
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
    Ok(active_project_fence(&service.store, project)?.generation)
}
fn preview(record: &IntegrationCheckRecord) -> (String, bool) {
    let definition = &record.definitions[0].approved.definition;
    let text = format!(
        "{}\n{} {}\nDirectory: {}",
        definition.title,
        definition.program,
        definition.args.join(" "),
        definition.relative_cwd
    );
    let redacted = codeswitch_storage::redact_text(&text);
    let sanitized: String = redacted
        .chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let truncated = sanitized.chars().count() > 1200;
    (sanitized.chars().take(1200).collect(), truncated)
}
impl CoordinatorService {
    pub fn search_native_check_evidence(
        &self,
        session: &CoreSession,
        request: &NativeCheckEvidenceSearchRequest,
    ) -> Result<NativeCheckEvidenceSearchResult> {
        require(
            request.query.len() <= 4096
                && (1..=20).contains(&request.limit)
                && !request.batch_id.is_some_and(|id| id.is_nil()),
        )?;
        let start = Instant::now();
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let lifecycle = scope(self, session, request.project_id)?;
        let filter = NativeCheckSearchScope {
            recorded_dates: request.recorded_dates.clone(),
            batch_id: request.batch_id.map(|id| id.to_string()),
            outcome: request.outcome.map(|v| match v {
                CheckCommandOutcome::ExitZero => NativeCheckSearchOutcome::ExitZero,
                CheckCommandOutcome::ExitNonzero => NativeCheckSearchOutcome::ExitNonzero,
                CheckCommandOutcome::Interrupted => NativeCheckSearchOutcome::Interrupted,
                CheckCommandOutcome::Unknown => NativeCheckSearchOutcome::Unknown,
            }),
        };
        within(start)?;
        let rows = self
            .store
            .search_native_check_events(
                &request.project_id.to_string(),
                &request.query,
                &filter,
                request.limit + 1,
            )
            .map_err(persist)?;
        let mut matches = Vec::with_capacity(rows.len());
        for row in rows {
            within(start)?;
            let record = authenticate(self, request.project_id, &row)?;
            if let Some(dates) = &request.recorded_dates {
                require(dates.contains(&row.recorded_at).map_err(persist)?)?;
            }
            require(
                request
                    .batch_id
                    .is_none_or(|id| id == record.request.command_id)
                    && request
                        .outcome
                        .is_none_or(|v| v == record.results[0].outcome),
            )?;
            let (preview, preview_truncated) = preview(&record);
            matches.push(NativeCheckEvidenceSearchHit {
                reference: reference(request.project_id, &record, &row)?,
                recorded_at: row.recorded_at,
                title: record.definitions[0].approved.definition.title.clone(),
                preview,
                preview_truncated,
                outcome: record.results[0].outcome,
                synthetic_runtime: record.synthetic_runtime,
                execution_available: false,
            });
        }
        require(scope(self, session, request.project_id)? == lifecycle)?;
        within(start)?;
        budget.check().map_err(persist)?;
        let has_more = matches.len() > request.limit;
        matches.truncate(request.limit);
        Ok(NativeCheckEvidenceSearchResult {
            project_id: request.project_id,
            lifecycle_generation: lifecycle,
            matches,
            has_more,
            omissions: vec!["Only retained, project-attributed native integration check observations are supported. Provider claims, unobserved checks and legacy records without authenticated ownership are omitted.".into()],
            execution_available: false,
        })
    }
    pub fn read_native_check_evidence(
        &self,
        session: &CoreSession,
        request: &NativeCheckEvidenceReadRequest,
    ) -> Result<NativeCheckEvidenceReadResult> {
        valid(&request.reference)?;
        let selected = &request.reference;
        let start = Instant::now();
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let lifecycle = scope(self, session, selected.project_id)?;
        let result = exact_observation_under_dispatch(self, selected, lifecycle)?;
        require(scope(self, session, selected.project_id)? == lifecycle)?;
        within(start)?;
        budget.check().map_err(persist)?;
        Ok(result)
    }
}

// Caller holds the Store dispatch/lifecycle fence across the bounded export.
pub(crate) fn export_observation(
    service: &CoordinatorService,
    project: Uuid,
    lifecycle: u64,
    row: EventRecord,
) -> Result<NativeCheckEvidenceReadResult> {
    let record = authenticate(service, project, &row)?;
    portable_observation(project, lifecycle, row, record)
}
fn portable_observation(
    project: Uuid,
    lifecycle: u64,
    row: EventRecord,
    record: IntegrationCheckRecord,
) -> Result<NativeCheckEvidenceReadResult> {
    let definition = &record.definitions[0];
    Ok(NativeCheckEvidenceReadResult {
            project_id: project, lifecycle_generation: lifecycle, reference: reference(project, &record, &row)?,
            recorded_at: row.recorded_at, title: definition.approved.definition.title.clone(), purpose: definition.approved.definition.purpose.clone(),
            program: definition.approved.definition.program.clone(), arguments: definition.approved.definition.args.clone(),
            relative_cwd: definition.approved.definition.relative_cwd.clone(), check_id: definition.pin.check_id,
            definition_revision: definition.pin.definition_revision, definition_digest: definition.pin.definition_hash.clone(),
            runtime_id: record.runtime_id, runtime_digest: record.runtime_digest, synthetic_runtime: record.synthetic_runtime,
            result: record.results[0].clone(),
            omissions: vec!["This evidence view includes retained output references, not output bodies. It does not reconstruct missing command output.".into()],
            execution_available: false,
        })
}

/// Internal exact reader; caller holds its current project/Core dispatch gate.
pub(crate) fn exact_observation_under_dispatch(
    service: &CoordinatorService,
    selected: &NativeCheckEvidenceRef,
    generation: u64,
) -> Result<NativeCheckEvidenceReadResult> {
    valid(selected)?;
    let row = service
        .store
        .read_native_check_candidate(
            &selected.project_id.to_string(),
            &selected.batch_id.to_string(),
            &selected.event_id.to_string(),
        )
        .map_err(persist)?
        .ok_or_else(unavailable)?;
    let record = authenticate(service, selected.project_id, &row)?;
    require(reference(selected.project_id, &record, &row)? == *selected)?;
    portable_observation(selected.project_id, generation, row, record)
}
