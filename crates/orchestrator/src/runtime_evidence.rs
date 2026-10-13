//! Historical installation observations. Neither saved reports nor read cursors
//! can enroll a native profile, authorize execution, or restart an inspection.
use crate::{
    execution::{self, CoreSession, ExecutionAuthority},
    service::CoordinatorService,
    Error, Result,
};
use codeswitch_providers::{
    connection::inspection::{
        CodexConfigurationSummary, CodexRuntimeInspection, InspectionEnvironment,
        InspectionLimitation, MeasuredExecutable,
    },
    ConnectionObservation, ProviderKind,
};
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, NewEvent, ProjectionGuard,
    ProjectionUpdate, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use uuid::Uuid;

const HEAD: &str = "runtime.inspection.head.v1";
const SCOPE: &str = "application:runtime-inspection";
const MAX_SEQUENCE: u64 = 9_007_199_254_740_990;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InspectCodexRuntimeRequest {
    pub command_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeInspectionHistoryInput {
    pub before_sequence: Option<u64>,
    pub limit: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InspectionState {
    Pending,
    Completed,
    Failed,
    Interrupted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InspectionIssue {
    ProbeFailed,
    OwnerLost,
}

/// Serializable historical data, deliberately a different type from the trusted
/// probe result. This type is never accepted by profile enrollment or probe APIs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedInspectionReport {
    pub provider: ProviderKind,
    pub observed_at: String,
    pub executable: MeasuredExecutable,
    pub runtime_version: String,
    pub inspection_cwd: PathBuf,
    pub environment: InspectionEnvironment,
    pub configuration: CodexConfigurationSummary,
    pub connection: ConnectionObservation,
    pub inspection_digest: String,
    pub execution_eligible: bool,
    pub credential_precedence_verified: bool,
    pub limitations: Vec<InspectionLimitation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuity_isolation:
        Option<codeswitch_providers::ordinary_isolation_host::ContinuityIsolationObservation>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeInspectionSource {
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub revision: u64,
    pub kind: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeInspectionRecord {
    pub command_id: Uuid,
    pub sequence: u64,
    pub revision: u64,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub started_at: String,
    pub completed_at: Option<String>,
    pub state: InspectionState,
    pub report: Option<SavedInspectionReport>,
    pub issue: Option<InspectionIssue>,
    pub sources: Vec<RuntimeInspectionSource>,
    pub execution_eligible: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeInspectionHistoryPage {
    pub items: Vec<RuntimeInspectionRecord>,
    pub next_before_sequence: Option<u64>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    sequence: u64,
    command_id: Uuid,
}

pub enum InspectionPreparation {
    Existing(Box<RuntimeInspectionRecord>),
    Start(Box<InspectionTicket>),
}
/// Sealed, non-cloneable and non-serializable ownership of one committed intent.
pub struct InspectionTicket {
    record: RuntimeInspectionRecord,
}
/// Retain this exact completion to retry persistence without repeating a probe.
pub struct InspectionCompletion {
    record: RuntimeInspectionRecord,
}
impl InspectionTicket {
    pub fn finish(self, report: Option<CodexRuntimeInspection>) -> Result<InspectionCompletion> {
        let mut record = self.record;
        record.revision = 2;
        record.completed_at = Some(chrono::Utc::now().to_rfc3339());
        record.report = report
            .map(|report| serde_json::from_value(value(&report)?).map_err(persistence))
            .transpose()?;
        record.state = if record.report.is_some() {
            InspectionState::Completed
        } else {
            InspectionState::Failed
        };
        record.issue = if record.report.is_some() {
            None
        } else {
            Some(InspectionIssue::ProbeFailed)
        };
        validate_record(&record)?;
        Ok(InspectionCompletion { record })
    }
}

pub struct RuntimeEvidenceService<'a> {
    store: &'a Store,
}
impl CoordinatorService {
    pub fn runtime_evidence(&self) -> RuntimeEvidenceService<'_> {
        RuntimeEvidenceService { store: &self.store }
    }
}
impl<'a> RuntimeEvidenceService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }
    pub fn prepare(
        &self,
        session: &CoreSession,
        request: &InspectCodexRuntimeRequest,
    ) -> Result<InspectionPreparation> {
        valid_id(request.command_id)?;
        // Serialize just the durable transition; no native IO under this gate.
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let guard = self.current(session)?;
        if let Some(record) = self.read_stored(request.command_id)? {
            return Ok(InspectionPreparation::Existing(Box::new(view(
                record, session,
            ))));
        }
        let previous = self.head()?;
        let sequence = previous
            .checked_add(1)
            .filter(|x| *x <= MAX_SEQUENCE)
            .ok_or_else(invalid)?;
        let record = RuntimeInspectionRecord {
            command_id: request.command_id,
            sequence,
            revision: 1,
            core_instance: session.instance(),
            core_generation: session.generation(),
            started_at: chrono::Utc::now().to_rfc3339(),
            completed_at: None,
            state: InspectionState::Pending,
            report: None,
            issue: None,
            sources: vec![],
            execution_eligible: false,
        };
        let index = value(&Head {
            sequence,
            command_id: request.command_id,
        })?;
        let result = self
            .store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(request.command_id),
                0,
                &command(request.command_id, 1),
                &value(&record)?,
                &[event(&record)?],
                &[
                    ProjectionUpdate {
                        key: HEAD.into(),
                        expected_revision: previous,
                        value: index.clone(),
                    },
                    ProjectionUpdate {
                        key: slot(sequence),
                        expected_revision: 0,
                        value: index,
                    },
                ],
                &[guard],
                &inspection_inventory(&record),
            )
            .map_err(persistence)?;
        if result.duplicate {
            return Err(invalid());
        }
        Ok(InspectionPreparation::Start(Box::new(InspectionTicket {
            record,
        })))
    }

    pub fn commit(
        &self,
        session: &CoreSession,
        completion: &InspectionCompletion,
    ) -> Result<RuntimeInspectionRecord> {
        let record = &completion.record;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let guard = self.current(session)?;
        if record.core_instance != session.instance()
            || record.core_generation != session.generation()
        {
            return Err(stale());
        }
        let existing = self.read_stored(record.command_id)?.ok_or_else(invalid)?;
        if existing.revision == 2 {
            let mut original = existing.clone();
            original.sources.clear();
            if value(&original)? != value(record)? {
                return Err(invalid());
            }
            return Ok(view(existing, session));
        }
        let mut intent = record.clone();
        reset_to_intent(&mut intent);
        let mut original = existing;
        original.sources.clear();
        if value(&intent)? != value(&original)? {
            return Err(invalid());
        }
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(record.command_id),
                1,
                &command(record.command_id, 2),
                &value(record)?,
                &[event(record)?],
                &[],
                &[guard],
                &inspection_inventory(record),
            )
            .map_err(persistence)?;
        Ok(view(
            self.read_stored(record.command_id)?.ok_or_else(invalid)?,
            session,
        ))
    }

    pub fn get(
        &self,
        session: &CoreSession,
        request: &InspectCodexRuntimeRequest,
    ) -> Result<Option<RuntimeInspectionRecord>> {
        valid_id(request.command_id)?;
        self.current(session)?;
        let record = self
            .read_stored(request.command_id)?
            .map(|r| view(r, session));
        self.current(session)?;
        Ok(record)
    }

    /// Newest-started first; a failed inspection never erases an earlier report.
    /// The exclusive numeric cursor freezes insertion order, not completion state.
    pub fn history(
        &self,
        session: &CoreSession,
        input: &RuntimeInspectionHistoryInput,
    ) -> Result<RuntimeInspectionHistoryPage> {
        if !(1..=16).contains(&input.limit)
            || input
                .before_sequence
                .is_some_and(|x| x == 0 || x > MAX_SEQUENCE + 1)
        {
            return Err(invalid_input());
        }
        self.current(session)?;
        let high = self.head()?;
        let mut next = input.before_sequence.unwrap_or(high + 1);
        if next > high + 1 {
            return Err(invalid_input());
        }
        let mut items = Vec::new();
        while next > 1 && items.len() < input.limit {
            next -= 1;
            let index = self
                .store
                .load_projection(&slot(next))
                .map_err(persistence)?
                .ok_or_else(invalid)?;
            let index_value: Head = serde_json::from_value(index.value).map_err(|_| invalid())?;
            if index.revision != 1 || index_value.sequence != next {
                return Err(invalid());
            }
            let record = self
                .read_stored(index_value.command_id)?
                .ok_or_else(invalid)?;
            if record.sequence != next {
                return Err(invalid());
            }
            items.push(view(record, session));
        }
        self.current(session)?;
        Ok(RuntimeInspectionHistoryPage {
            items,
            next_before_sequence: (next > 1).then_some(next),
        })
    }

    fn current(&self, session: &CoreSession) -> Result<ProjectionGuard> {
        let state = ExecutionAuthority::new(self.store).snapshot()?;
        if state.core_instance != Some(session.instance())
            || state.core_generation != session.generation()
        {
            return Err(stale());
        }
        Ok(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: state.revision,
        })
    }
    fn head(&self) -> Result<u64> {
        let Some(p) = self.store.load_projection(HEAD).map_err(persistence)? else {
            return Ok(0);
        };
        let head: Head = serde_json::from_value(p.value).map_err(|_| invalid())?;
        let record = self.read_stored(head.command_id)?.ok_or_else(invalid)?;
        if p.revision != head.sequence || record.sequence != head.sequence || head.sequence == 0 {
            return Err(invalid());
        }
        Ok(head.sequence)
    }
    fn read_stored(&self, id: Uuid) -> Result<Option<RuntimeInspectionRecord>> {
        let Some(p) = self.store.load_projection(&key(id)).map_err(persistence)? else {
            return Ok(None);
        };
        let mut record: RuntimeInspectionRecord =
            serde_json::from_value(p.value).map_err(|_| invalid())?;
        validate_record(&record)?;
        if record.command_id != id || record.revision != p.revision || !record.sources.is_empty() {
            return Err(invalid());
        }
        let mut intent = record.clone();
        reset_to_intent(&mut intent);
        let mut sources = vec![self.authenticate(&intent)?];
        if record.revision == 2 {
            sources.push(self.authenticate(&record)?);
        }
        record.sources = sources;
        Ok(Some(record))
    }
    fn authenticate(&self, record: &RuntimeInspectionRecord) -> Result<RuntimeInspectionSource> {
        let id = command(record.command_id, record.revision);
        let proof = self
            .store
            .load_command_evidence(&key(record.command_id), &id)
            .map_err(persistence)?
            .ok_or_else(invalid)?;
        let expected = event(record)?;
        if proof.projection != value(record)?
            || proof.result.revision != record.revision
            || proof.events.len() != 1
        {
            return Err(invalid());
        }
        let source = &proof.events[0];
        if source.project_id != SCOPE
            || source.kind != expected.kind
            || source.payload != expected.payload
        {
            return Err(invalid());
        }
        Ok(RuntimeInspectionSource {
            command_id: id,
            event_id: source.id.clone(),
            event_sequence: source.sequence,
            revision: record.revision,
            kind: source.kind.clone(),
        })
    }
}
fn view(mut record: RuntimeInspectionRecord, session: &CoreSession) -> RuntimeInspectionRecord {
    if record.state == InspectionState::Pending
        && (record.core_instance != session.instance()
            || record.core_generation != session.generation())
    {
        record.state = InspectionState::Interrupted;
        record.issue = Some(InspectionIssue::OwnerLost);
    }
    record
}
fn reset_to_intent(record: &mut RuntimeInspectionRecord) {
    record.revision = 1;
    record.completed_at = None;
    record.state = InspectionState::Pending;
    record.report = None;
    record.issue = None;
    record.sources.clear();
}
fn validate_record(r: &RuntimeInspectionRecord) -> Result<()> {
    valid_id(r.command_id)?;
    if r.sequence == 0
        || r.sequence > MAX_SEQUENCE
        || r.core_instance.is_nil()
        || r.core_generation == 0
        || r.execution_eligible
        || chrono::DateTime::parse_from_rfc3339(&r.started_at).is_err()
    {
        return Err(invalid());
    }
    match r.state {
        InspectionState::Pending
            if r.revision == 1
                && r.completed_at.is_none()
                && r.report.is_none()
                && r.issue.is_none() => {}
        InspectionState::Completed
            if r.revision == 2 && r.report.is_some() && r.issue.is_none() => {}
        InspectionState::Failed
            if r.revision == 2
                && r.report.is_none()
                && r.issue == Some(InspectionIssue::ProbeFailed) => {}
        _ => return Err(invalid()),
    }
    if r.revision == 2
        && r.completed_at
            .as_deref()
            .is_none_or(|t| chrono::DateTime::parse_from_rfc3339(t).is_err())
    {
        return Err(invalid());
    }
    if let Some(report) = &r.report {
        if report.provider != ProviderKind::Codex
            || report.inspection_cwd != std::path::Path::new("/")
            || report.execution_eligible
            || report.credential_precedence_verified
            || report.connection.execution_eligible
            || report.connection.credential_precedence_verified
            || report.connection.provider != ProviderKind::Codex
            || !report.executable.path.is_absolute()
            || !sha(&report.inspection_digest)
            || !sha(&report.executable.sha256)
            || report
                .continuity_isolation
                .as_ref()
                .is_some_and(|value| !value.is_consistent())
            || report.limitations.is_empty()
            || chrono::DateTime::parse_from_rfc3339(&report.observed_at).is_err()
            || serde_json::to_vec(report).map_err(persistence)?.len() > 32768
        {
            return Err(invalid());
        }
    }
    Ok(())
}
// Installation observations are shared application metadata. Runtime paths in
// the inline report are observations, not ownership of the executable or disk.
fn inspection_inventory(record: &RuntimeInspectionRecord) -> CommitInventory {
    let attribution = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let mut inventory = CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        events: vec![attribution.clone()],
        companions: Default::default(),
    };
    if record.revision == 1 {
        inventory
            .companions
            .insert(HEAD.into(), attribution.clone());
        inventory
            .companions
            .insert(slot(record.sequence), attribution);
    }
    inventory
}
fn event(record: &RuntimeInspectionRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        SCOPE,
        if record.revision == 1 {
            "runtimeInspectionPrepared"
        } else {
            "runtimeInspectionRecorded"
        },
        serde_json::json!({"commandId":record.command_id,"revision":record.revision,"recordDigest":format!("{:x}",Sha256::digest(serde_json::to_vec(record).map_err(persistence)?))}),
    ))
}
fn key(id: Uuid) -> String {
    format!("runtime.inspection.record.v1:{id}")
}
fn slot(sequence: u64) -> String {
    format!("runtime.inspection.slot.v1:{sequence:020}")
}
fn command(id: Uuid, revision: u64) -> String {
    format!("runtime-inspection-{id}-{revision}")
}
fn valid_id(id: Uuid) -> Result<()> {
    if id.is_nil() {
        Err(invalid_input())
    } else {
        Ok(())
    }
}
fn sha(v: &str) -> bool {
    v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit())
}
fn value(v: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(persistence)
}
fn invalid_input() -> Error {
    Error::InvalidInput("Invalid runtime inspection request.".into())
}
fn invalid() -> Error {
    Error::InvalidState("Runtime inspection evidence is inconsistent.".into())
}
fn stale() -> Error {
    Error::Permission("Runtime inspection requires the current application lifecycle.".into())
}
fn persistence(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}

#[cfg(test)]
#[path = "runtime_evidence_tests.rs"]
mod tests;
