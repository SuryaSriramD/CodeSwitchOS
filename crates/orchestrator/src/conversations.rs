//! Persistent project conversation navigation. No execution or provider authority.
use super::{
    digest, persistence, selection_key, validate_command_id, CoordinatorService, CoreSession,
    ProductionSelection, ProductionSelectionRequest, WorkerIdentity,
};
use crate::{plans::PlanRegistry, Error, Result};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::{
    redact_text, CommitInventory, NewEvent, ProjectionGuard, ProjectionUpdate,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

const LIMIT: usize = 64;
const RECORD_BYTES: usize = 256 * 1024;
fn key(project: Uuid) -> String {
    format!("desktop.conversations.v1.{project}")
}
// Store command IDs are database-global. Keep the caller's project-scoped ID
// unchanged in the request, catalog origins and receipt, and namespace only the
// underlying immutable command/inventory row (at most 197 bytes).
fn storage_command(project: Uuid, command: &str) -> String {
    format!("desktop.conversation-command.v1.{project}.{command}")
}
fn template_key(project: Uuid, conversation: Uuid) -> String {
    format!("desktop.conversation.v1.{project}.{conversation}")
}
fn invalid() -> Error {
    Error::Persistence("Saved conversation evidence is missing or inconsistent".into())
}
fn changed() -> Error {
    Error::InvalidState(
        "Conversation or project selection changed. Refresh before continuing.".into(),
    )
}
fn json(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persistence)
}
fn next(value: u64) -> Result<u64> {
    value
        .checked_add(1)
        .filter(|v| *v < i64::MAX as u64)
        .ok_or_else(invalid)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationListRequest {
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ConversationOperation {
    Create {
        title: String,
        objective: String,
        supervisor_provider: ProviderKind,
    },
    Select {
        conversation_id: Uuid,
    },
    Rename {
        conversation_id: Uuid,
        title: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationRequest {
    pub command_id: String,
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
    pub expected_catalog_revision: u64,
    pub expected_selection_revision: u64,
    pub expected_conversation_id: Option<Uuid>,
    pub operation: ConversationOperation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConversationOperationKind {
    Create,
    Select,
    Rename,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ConversationPlanState {
    Reserved,
    Registered,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSummary {
    pub conversation_id: Uuid,
    pub team_id: Uuid,
    pub title: String,
    pub title_redacted: bool,
    pub plan_state: ConversationPlanState,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationCatalogView {
    pub project_id: Uuid,
    pub project_revision: u64,
    pub revision: u64,
    pub selection_revision: u64,
    pub selected_conversation_id: Option<Uuid>,
    pub conversations: Vec<ConversationSummary>,
    pub limit: usize,
    pub execution_available: bool,
}
/// Historical identities only. Importing this data grants no plan, task, writer,
/// provider session, or supervisory capability.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LegacyConversationHistory {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub team_id: Uuid,
    pub title: String,
    pub objective: String,
    pub historical_parent_agent_id: Uuid,
    pub historical_tasks: Vec<LegacyTaskHistory>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LegacyTaskHistory {
    pub task_id: Uuid,
    pub agent_id: Uuid,
    pub title: String,
    pub depends_on: Vec<Uuid>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationReceipt {
    pub command_id: String,
    pub operation: ConversationOperationKind,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub team_id: Uuid,
    pub selected_conversation_id: Uuid,
    pub catalog_revision: u64,
    pub selection_revision: u64,
    pub reservation_persisted: bool,
    pub duplicate: bool,
    pub execution_available: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PlanSelectionSource {
    LegacyPrimary,
    ConversationCatalog { command_id: String },
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Origin {
    Legacy { command_id: String },
    Conversation { command_id: String },
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    conversation_id: Uuid,
    team_id: Uuid,
    title: String,
    title_redacted: bool,
    template_digest: String,
    origin: Origin,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Template {
    project_id: Uuid,
    selection: ProductionSelection,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selected {
    command_id: String,
    legacy_primary: bool,
    selection: ProductionSelection,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    revision: u64,
    project_id: Uuid,
    command_id: String,
    request_digest: String,
    entries: BTreeMap<String, Entry>,
    selected: Selected,
    receipt: ConversationReceipt,
}
fn title(value: &str) -> Result<()> {
    if value.trim().is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(Error::InvalidInput(
            "Use a conversation title of 1–256 bytes without control characters".into(),
        ));
    }
    Ok(())
}
impl ConversationRequest {
    pub fn validate_shape(&self) -> Result<()> {
        validate_command_id(&self.command_id)?;
        if self.expected_project_id.is_nil()
            || self.expected_conversation_id.is_some_and(|id| id.is_nil())
            || [
                self.expected_project_revision,
                self.expected_catalog_revision,
                self.expected_selection_revision,
            ]
            .iter()
            .any(|v| *v >= i64::MAX as u64)
            || (self.expected_selection_revision == 0) != self.expected_conversation_id.is_none()
        {
            return Err(Error::InvalidInput("Invalid conversation binding".into()));
        }
        match &self.operation {
            ConversationOperation::Create {
                title: name,
                objective,
                ..
            } => {
                title(name)?;
                if objective.trim().is_empty()
                    || objective.len() > 16 * 1024
                    || objective
                        .chars()
                        .any(|c| c == '\0' || (c.is_control() && c != '\n' && c != '\t'))
                {
                    return Err(Error::InvalidInput("Provide a bounded conversation objective without unsupported control characters".into()));
                }
            }
            ConversationOperation::Select { conversation_id }
            | ConversationOperation::Rename {
                conversation_id, ..
            } => {
                if conversation_id.is_nil() {
                    return Err(Error::InvalidInput("Invalid conversation identity".into()));
                }
                if let ConversationOperation::Rename { title: name, .. } = &self.operation {
                    title(name)?;
                }
            }
        }
        Ok(())
    }
}
fn kind(operation: &ConversationOperation) -> ConversationOperationKind {
    match operation {
        ConversationOperation::Create { .. } => ConversationOperationKind::Create,
        ConversationOperation::Select { .. } => ConversationOperationKind::Select,
        ConversationOperation::Rename { .. } => ConversationOperationKind::Rename,
    }
}
fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn validate_catalog(c: &Catalog, project: Uuid) -> Result<()> {
    let receipt = &c.receipt;
    if c.project_id != project
        || project.is_nil()
        || c.revision == 0
        || c.revision >= i64::MAX as u64
        || c.entries.is_empty()
        || c.entries.len() > LIMIT
        || !is_digest(&c.request_digest)
        || c.command_id != receipt.command_id
        || receipt.project_id != project
        || receipt.catalog_revision != c.revision
        || receipt.selection_revision != c.selected.selection.revision
        || receipt.selected_conversation_id != c.selected.selection.conversation_id
        || !receipt.reservation_persisted
        || receipt.execution_available
        || receipt.duplicate
    {
        return Err(invalid());
    }
    validate_command_id(&c.command_id)?;
    validate_command_id(&c.selected.command_id)?;
    super::validate_selection_shape(
        &c.selected.selection,
        project,
        c.selected.selection.revision,
    )?;
    let mut ids = BTreeSet::from([project]);
    for (id, entry) in &c.entries {
        title(&entry.title)?;
        if *id != entry.conversation_id.to_string()
            || entry.title != entry.title.trim()
            || redact_text(&entry.title) != entry.title
            || entry.conversation_id.is_nil()
            || entry.team_id.is_nil()
            || !ids.insert(entry.conversation_id)
            || !ids.insert(entry.team_id)
            || !is_digest(&entry.template_digest)
        {
            return Err(invalid());
        }
        match &entry.origin {
            Origin::Legacy { command_id } | Origin::Conversation { command_id } => {
                validate_command_id(command_id)?
            }
        }
    }
    let active = c
        .entries
        .get(&receipt.selected_conversation_id.to_string())
        .ok_or_else(invalid)?;
    let target = c
        .entries
        .get(&receipt.conversation_id.to_string())
        .ok_or_else(invalid)?;
    if active.team_id != c.selected.selection.team_id || target.team_id != receipt.team_id {
        return Err(invalid());
    }
    if serde_json::to_vec(c).map_err(persistence)?.len() > RECORD_BYTES {
        return Err(invalid());
    }
    Ok(())
}
fn original_catalog(
    service: &CoordinatorService,
    project: Uuid,
    command: &str,
) -> Result<Option<Catalog>> {
    stored_catalog(service, project, &storage_command(project, command))
}
fn stored_catalog(
    service: &CoordinatorService,
    project: Uuid,
    stored_command: &str,
) -> Result<Option<Catalog>> {
    let Some(proof) = service
        .store
        .load_command_evidence(&key(project), stored_command)
        .map_err(persistence)?
    else {
        return Ok(None);
    };
    let c: Catalog = serde_json::from_value(proof.projection.clone()).map_err(persistence)?;
    validate_catalog(&c, project)?;
    let event = proof.events.first().ok_or_else(invalid)?;
    if storage_command(project, &c.command_id) != stored_command
        || proof.result.revision != c.revision
        || proof.result.duplicate
        || proof.events.len() != 1
        || event.project_id != project.to_string()
        || event.kind != "projectConversationChanged"
        || event.sequence == 0
        || Uuid::parse_str(&event.id).ok().is_none_or(|id| id.is_nil())
        || event.payload != json(&c.receipt)?
    {
        return Err(invalid());
    }
    Ok(Some(c))
}
fn current_catalog(service: &CoordinatorService, project: Uuid) -> Result<Option<Catalog>> {
    let head = service
        .store
        .load_projection(&key(project))
        .map_err(persistence)?;
    let latest = service
        .store
        .latest_command_id(&key(project))
        .map_err(persistence)?;
    match (head, latest) {
        (None, None) => Ok(None),
        (Some(head), Some(command)) => {
            let c = stored_catalog(service, project, &command)?.ok_or_else(invalid)?;
            if head.revision != c.revision || head.value != json(&c)? {
                return Err(invalid());
            }
            Ok(Some(c))
        }
        _ => Err(invalid()),
    }
}
fn legacy_source(service: &CoordinatorService, selection: &ProductionSelection) -> Result<String> {
    let selected_key = selection_key(selection.project_id);
    let command = service
        .store
        .latest_command_id(&selected_key)
        .map_err(persistence)?
        .ok_or_else(invalid)?;
    let proof = service
        .store
        .load_command_evidence(&selected_key, &command)
        .map_err(persistence)?
        .ok_or_else(invalid)?;
    let event = proof.events.first().ok_or_else(invalid)?;
    if selection.revision != 1
        || proof.result.revision != selection.revision
        || proof.projection != json(selection)?
        || proof.events.len() != 1
        || event.kind != "productionPlanSelectionReserved"
        || event.project_id != selection.project_id.to_string()
        || event.sequence == 0
        || Uuid::parse_str(&event.id).ok().is_none_or(|id| id.is_nil())
        || event.payload
            != serde_json::json!({"teamId":selection.team_id,"conversationId":selection.conversation_id,"actor":"user"})
    {
        return Err(invalid());
    }
    Ok(command)
}
fn catalog_selection(
    service: &CoordinatorService,
    c: &Catalog,
    selection: &ProductionSelection,
) -> Result<()> {
    if json(&c.selected.selection)? != json(selection)? {
        return Err(invalid());
    }
    if c.selected.legacy_primary {
        if legacy_source(service, selection)? != c.selected.command_id {
            return Err(invalid());
        }
        return Ok(());
    }
    let original =
        original_catalog(service, c.project_id, &c.selected.command_id)?.ok_or_else(invalid)?;
    if original.selected.legacy_primary
        || original.selected.command_id != original.command_id
        || json(&original.selected.selection)? != json(selection)?
        || !matches!(
            original.receipt.operation,
            ConversationOperationKind::Create | ConversationOperationKind::Select
        )
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn validate_absent_selection(service: &CoordinatorService, project: Uuid) -> Result<()> {
    if service
        .store
        .load_projection(&key(project))
        .map_err(persistence)?
        .is_some()
        || service
            .store
            .latest_command_id(&key(project))
            .map_err(persistence)?
            .is_some()
    {
        return Err(invalid());
    }
    Ok(())
}
#[cfg(test)]
pub(super) fn selection_view(
    record: Option<codeswitch_storage::Projection>,
) -> Option<codeswitch_storage::Projection> {
    if hooks::MISSING_SELECTION.get() {
        None
    } else {
        record
    }
}
// Called by the existing loader without recursively reading that loader.
pub(super) fn validate_catalog_binding(
    service: &CoordinatorService,
    project: Uuid,
    selection: &ProductionSelection,
) -> Result<()> {
    if let Some(c) = current_catalog(service, project)? {
        catalog_selection(service, &c, selection)?;
    } else if selection.revision != 1 {
        return Err(invalid());
    }
    Ok(())
}
fn template(service: &CoordinatorService, project: Uuid, entry: &Entry) -> Result<Template> {
    let record = service
        .store
        .load_projection(&template_key(project, entry.conversation_id))
        .map_err(persistence)?
        .ok_or_else(invalid)?;
    let t: Template = serde_json::from_value(record.value).map_err(persistence)?;
    super::validate_selection_shape(&t.selection, project, t.selection.revision)?;
    if record.revision != 1
        || t.project_id != project
        || t.selection.conversation_id != entry.conversation_id
        || t.selection.team_id != entry.team_id
        || digest(&t)? != entry.template_digest
    {
        return Err(invalid());
    }
    match &entry.origin {
        Origin::Conversation { command_id } => {
            let c = original_catalog(service, project, command_id)?.ok_or_else(invalid)?;
            let original = c
                .entries
                .get(&entry.conversation_id.to_string())
                .ok_or_else(invalid)?;
            if c.receipt.operation != ConversationOperationKind::Create
                || c.receipt.conversation_id != entry.conversation_id
                || original.template_digest != entry.template_digest
                || original.team_id != entry.team_id
                || json(&c.selected.selection)? != json(&t.selection)?
            {
                return Err(invalid());
            }
        }
        Origin::Legacy { command_id } => {
            let proof = service
                .store
                .load_command_evidence(&selection_key(project), command_id)
                .map_err(persistence)?
                .ok_or_else(invalid)?;
            let event = proof.events.first().ok_or_else(invalid)?;
            if t.selection.revision != 1
                || proof.result.revision != 1
                || proof.projection != json(&t.selection)?
                || proof.events.len() != 1
                || event.kind != "productionPlanSelectionReserved"
                || event.project_id != project.to_string()
                || event.sequence == 0
                || Uuid::parse_str(&event.id).ok().is_none_or(|id| id.is_nil())
                || event.payload
                    != serde_json::json!({"teamId":t.selection.team_id,"conversationId":t.selection.conversation_id,"actor":"user"})
            {
                return Err(invalid());
            }
        }
    }
    Ok(t)
}

impl CoordinatorService {
    pub(crate) fn authenticated_plan_selection(
        &self,
        project: Uuid,
    ) -> Result<Option<(ProductionSelection, ProjectionGuard, PlanSelectionSource)>> {
        if project.is_nil() {
            return Err(invalid());
        }
        let catalog = current_catalog(self, project)?;
        let Some(selection) = self.load_plan_selection(project)? else {
            if catalog.is_some()
                || self
                    .store
                    .latest_command_id(&selection_key(project))
                    .map_err(persistence)?
                    .is_some()
            {
                return Err(invalid());
            }
            return Ok(None);
        };
        let source = if let Some(c) = catalog {
            catalog_selection(self, &c, &selection)?;
            if c.selected.legacy_primary {
                PlanSelectionSource::LegacyPrimary
            } else {
                PlanSelectionSource::ConversationCatalog {
                    command_id: c.selected.command_id,
                }
            }
        } else {
            legacy_source(self, &selection)?;
            PlanSelectionSource::LegacyPrimary
        };
        let guard = ProjectionGuard {
            key: selection_key(project),
            expected_revision: selection.revision,
        };
        Ok(Some((selection, guard, source)))
    }
    /// Authenticate saved conversation history without changing current selection.
    pub fn legacy_conversation_history(
        &self,
        session: &CoreSession,
        project: Uuid,
    ) -> Result<Vec<LegacyConversationHistory>> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        self.plan_core_guard(session)?;
        if !self
            .project_catalog(session)?
            .projects
            .iter()
            .any(|p| p.id == project.to_string())
        {
            return Err(invalid());
        }
        let catalog = current_catalog(self, project)?;
        let selected = self.authenticated_plan_selection(project)?.map(|v| v.0);
        let entries = if let Some(c) = &catalog {
            c.entries.values().cloned().collect::<Vec<_>>()
        } else if let Some(selection) = &selected {
            vec![legacy_entry(selection, legacy_source(self, selection)?)?]
        } else {
            vec![]
        };
        let mut result = Vec::new();
        for entry in entries {
            let selection = if catalog.is_some() {
                template(self, project, &entry)?.selection
            } else {
                selected.clone().ok_or_else(invalid)?
            };
            let team = PlanRegistry::new(&self.store).authenticated_snapshot(entry.team_id)?;
            if team.as_ref().is_some_and(|t| {
                t.project_id != project || t.conversation_id != entry.conversation_id
            }) {
                return Err(invalid());
            }
            let tasks = team
                .as_ref()
                .map(|t| {
                    t.assignment_history
                        .values()
                        .map(|a| LegacyTaskHistory {
                            task_id: a.id,
                            agent_id: a.worker_id,
                            title: a.title.clone(),
                            depends_on: a.depends_on.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            result.push(LegacyConversationHistory {
                project_id: project,
                conversation_id: entry.conversation_id,
                team_id: entry.team_id,
                title: entry.title,
                objective: team.map(|t| t.objective).unwrap_or(selection.objective),
                historical_parent_agent_id: selection.supervisor_id,
                historical_tasks: tasks,
            });
        }
        Ok(result)
    }
    pub fn conversation_catalog(
        &self,
        session: &CoreSession,
        request: &ConversationListRequest,
    ) -> Result<ConversationCatalogView> {
        if request.expected_project_id.is_nil()
            || request.expected_project_revision >= i64::MAX as u64
        {
            return Err(Error::InvalidInput(
                "Invalid conversation list binding".into(),
            ));
        }
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        self.plan_core_guard(session)?;
        let (_, project) = crate::service::projects::authenticated_current_project(
            &self.store,
            request.expected_project_id,
        )?;
        if project.expected_revision != request.expected_project_revision {
            return Err(changed());
        }
        let catalog = current_catalog(self, request.expected_project_id)?;
        let selection = self
            .authenticated_plan_selection(request.expected_project_id)?
            .map(|v| v.0);
        let revision = catalog.as_ref().map_or(0, |c| c.revision);
        let entries = if let Some(c) = catalog {
            c.entries.into_values().collect::<Vec<_>>()
        } else if let Some(s) = &selection {
            vec![legacy_entry(s, legacy_source(self, s)?)?]
        } else {
            Vec::new()
        };
        let mut conversations = Vec::with_capacity(entries.len());
        for entry in entries {
            // Legacy reads do not materialize a template or advance any projection.
            if revision > 0 {
                template(self, request.expected_project_id, &entry)?;
            }
            let team = PlanRegistry::new(&self.store).authenticated_snapshot(entry.team_id)?;
            if team.as_ref().is_some_and(|t| {
                t.project_id != request.expected_project_id
                    || t.conversation_id != entry.conversation_id
            }) {
                return Err(invalid());
            }
            conversations.push(ConversationSummary {
                conversation_id: entry.conversation_id,
                team_id: entry.team_id,
                title: entry.title,
                title_redacted: entry.title_redacted,
                plan_state: if team.is_some() {
                    ConversationPlanState::Registered
                } else {
                    ConversationPlanState::Reserved
                },
            });
        }
        Ok(ConversationCatalogView {
            project_id: request.expected_project_id,
            project_revision: project.expected_revision,
            revision,
            selection_revision: selection.as_ref().map_or(0, |s| s.revision),
            selected_conversation_id: selection.map(|s| s.conversation_id),
            conversations,
            limit: LIMIT,
            execution_available: false,
        })
    }
    pub fn conversation_receipt(
        &self,
        session: &CoreSession,
        request: &ConversationRequest,
    ) -> Result<Option<ConversationReceipt>> {
        request.validate_shape()?;
        self.plan_core_guard(session)?;
        let original = self.original_conversation(request)?;
        self.plan_core_guard(session)?;
        Ok(original.map(|mut r| {
            r.duplicate = true;
            r
        }))
    }
    fn original_conversation(
        &self,
        request: &ConversationRequest,
    ) -> Result<Option<ConversationReceipt>> {
        let Some(c) = original_catalog(self, request.expected_project_id, &request.command_id)?
        else {
            return Ok(None);
        };
        if c.request_digest != digest(request)? || c.receipt.operation != kind(&request.operation) {
            return Err(Error::InvalidInput(
                "Conversation command identity was already used for different input".into(),
            ));
        }
        match &request.operation {
            ConversationOperation::Select { conversation_id }
            | ConversationOperation::Rename {
                conversation_id, ..
            } if *conversation_id != c.receipt.conversation_id => return Err(invalid()),
            _ => {}
        }
        Ok(Some(c.receipt))
    }
    pub fn change_conversation(
        &self,
        session: &CoreSession,
        request: &ConversationRequest,
    ) -> Result<ConversationReceipt> {
        request.validate_shape()?;
        // Exact persisted history precedes current project/catalog/selection checks.
        if let Some(original) = self.conversation_receipt(session, request)? {
            return Ok(original);
        }
        let receipt = {
            let gate = self.store.dispatch_guard().map_err(persistence)?;
            let core = self.plan_core_guard(session)?;
            if let Some(mut original) = self.original_conversation(request)? {
                original.duplicate = true;
                return Ok(original);
            }
            let (_, project) = crate::service::projects::authenticated_current_project(
                &self.store,
                request.expected_project_id,
            )?;
            if project.expected_revision != request.expected_project_revision {
                return Err(changed());
            }
            let old = current_catalog(self, request.expected_project_id)?;
            let old_revision = old.as_ref().map_or(0, |c| c.revision);
            let current = self
                .authenticated_plan_selection(request.expected_project_id)?
                .map(|v| v.0);
            let selection_revision = current.as_ref().map_or(0, |s| s.revision);
            if old_revision != request.expected_catalog_revision
                || selection_revision != request.expected_selection_revision
                || current.as_ref().map(|s| s.conversation_id) != request.expected_conversation_id
            {
                return Err(changed());
            }
            let mut updates = Vec::new();
            let (mut entries, mut selected) = if let Some(c) = old {
                (c.entries, Some(c.selected))
            } else if let Some(s) = &current {
                let command = legacy_source(self, s)?;
                let entry = legacy_entry(s, command.clone())?;
                let t = Template {
                    project_id: request.expected_project_id,
                    selection: s.clone(),
                };
                updates.push(ProjectionUpdate {
                    key: template_key(request.expected_project_id, s.conversation_id),
                    expected_revision: 0,
                    value: json(&t)?,
                });
                (
                    BTreeMap::from([(s.conversation_id.to_string(), entry)]),
                    Some(Selected {
                        command_id: command,
                        legacy_primary: true,
                        selection: s.clone(),
                    }),
                )
            } else {
                (BTreeMap::new(), None)
            };
            let target_id = match &request.operation {
                ConversationOperation::Create {
                    title: name,
                    objective,
                    supervisor_provider,
                } => {
                    if entries.len() >= LIMIT {
                        return Err(Error::InvalidInput(
                            "The project conversation list is full".into(),
                        ));
                    }
                    let s = ProductionSelection {
                        revision: next(selection_revision)?,
                        project_id: request.expected_project_id,
                        conversation_id: Uuid::new_v4(),
                        team_id: Uuid::new_v4(),
                        supervisor_id: Uuid::new_v4(),
                        supervisor_provider: *supervisor_provider,
                        objective: redact_text(objective),
                        redacted: redact_text(objective) != *objective,
                        slots: std::array::from_fn(|_| WorkerIdentity {
                            assignment_id: Uuid::new_v4(),
                            worker_id: Uuid::new_v4(),
                        }),
                        registration_digest: digest(request)?,
                    };
                    let t = Template {
                        project_id: request.expected_project_id,
                        selection: s.clone(),
                    };
                    let entry = Entry {
                        conversation_id: s.conversation_id,
                        team_id: s.team_id,
                        title: redact_text(name.trim()),
                        title_redacted: redact_text(name.trim()) != name.trim(),
                        template_digest: digest(&t)?,
                        origin: Origin::Conversation {
                            command_id: request.command_id.clone(),
                        },
                    };
                    entries.insert(s.conversation_id.to_string(), entry);
                    updates.push(ProjectionUpdate {
                        key: template_key(request.expected_project_id, s.conversation_id),
                        expected_revision: 0,
                        value: json(&t)?,
                    });
                    selected = Some(Selected {
                        command_id: request.command_id.clone(),
                        legacy_primary: false,
                        selection: s.clone(),
                    });
                    s.conversation_id
                }
                ConversationOperation::Select { conversation_id } => {
                    let entry = entries.get(&conversation_id.to_string()).ok_or_else(|| {
                        Error::InvalidInput(
                            "That conversation is unavailable in this project".into(),
                        )
                    })?;
                    let mut s = if old_revision == 0
                        && current
                            .as_ref()
                            .is_some_and(|s| s.conversation_id == *conversation_id)
                    {
                        current.clone().ok_or_else(invalid)?
                    } else {
                        template(self, request.expected_project_id, entry)?.selection
                    };
                    s.revision = next(selection_revision)?;
                    selected = Some(Selected {
                        command_id: request.command_id.clone(),
                        legacy_primary: false,
                        selection: s,
                    });
                    *conversation_id
                }
                ConversationOperation::Rename {
                    conversation_id,
                    title: name,
                } => {
                    let entry = entries
                        .get_mut(&conversation_id.to_string())
                        .ok_or_else(|| {
                            Error::InvalidInput(
                                "That conversation is unavailable in this project".into(),
                            )
                        })?;
                    if old_revision > 0 {
                        template(self, request.expected_project_id, entry)?;
                    }
                    entry.title = redact_text(name.trim());
                    entry.title_redacted = entry.title != name.trim();
                    *conversation_id
                }
            };
            let selected = selected.ok_or_else(invalid)?;
            let target = entries.get(&target_id.to_string()).ok_or_else(invalid)?;
            let receipt = ConversationReceipt {
                command_id: request.command_id.clone(),
                operation: kind(&request.operation),
                project_id: request.expected_project_id,
                conversation_id: target_id,
                team_id: target.team_id,
                selected_conversation_id: selected.selection.conversation_id,
                catalog_revision: next(old_revision)?,
                selection_revision: selected.selection.revision,
                reservation_persisted: true,
                duplicate: false,
                execution_available: false,
            };
            let changes_selection =
                !matches!(request.operation, ConversationOperation::Rename { .. });
            let mut guards = vec![project, core];
            if changes_selection {
                updates.push(ProjectionUpdate {
                    key: selection_key(request.expected_project_id),
                    expected_revision: selection_revision,
                    value: json(&selected.selection)?,
                });
            } else {
                guards.push(ProjectionGuard {
                    key: selection_key(request.expected_project_id),
                    expected_revision: selection_revision,
                });
            }
            let catalog = Catalog {
                revision: receipt.catalog_revision,
                project_id: request.expected_project_id,
                command_id: request.command_id.clone(),
                request_digest: digest(request)?,
                entries,
                selected,
                receipt: receipt.clone(),
            };
            validate_catalog(&catalog, request.expected_project_id)?;
            let event = NewEvent::new(
                request.expected_project_id.to_string(),
                "projectConversationChanged",
                json(&receipt)?,
            );
            let mut inventory =
                CommitInventory::project(&request.expected_project_id.to_string(), 1);
            for u in &updates {
                inventory.companions.insert(
                    u.key.clone(),
                    codeswitch_storage::InventoryAttribution::project(
                        request.expected_project_id.to_string(),
                    ),
                );
            }
            #[cfg(test)]
            hooks::before_commit(&mut guards)?;
            self.store
                .commit_with_inventory_with_dispatch(
                    &gate,
                    &key(request.expected_project_id),
                    old_revision,
                    &storage_command(request.expected_project_id, &request.command_id),
                    &json(&catalog)?,
                    &[event],
                    &updates,
                    &guards,
                    &inventory,
                )
                .map_err(persistence)?;
            #[cfg(test)]
            hooks::after_commit()?;
            receipt
        };
        if matches!(request.operation, ConversationOperation::Create { .. }) {
            self.finish_production_team(
                session,
                &ProductionSelectionRequest {
                    expected_project_id: receipt.project_id,
                    expected_selection_revision: receipt.selection_revision,
                    expected_team_id: receipt.team_id,
                },
            )?;
        }
        Ok(receipt)
    }
}
fn legacy_entry(selection: &ProductionSelection, command: String) -> Result<Entry> {
    Ok(Entry {
        conversation_id: selection.conversation_id,
        team_id: selection.team_id,
        title: "Original conversation".into(),
        title_redacted: false,
        template_digest: digest(&Template {
            project_id: selection.project_id,
            selection: selection.clone(),
        })?,
        origin: Origin::Legacy {
            command_id: command,
        },
    })
}
#[cfg(test)]
mod hooks {
    use super::*;
    use std::cell::Cell;
    thread_local! {pub(super) static MISSING_SELECTION:Cell<bool>=const{Cell::new(false)};pub(super) static STALE:Cell<bool>=const{Cell::new(false)};pub(super) static LOST:Cell<bool>=const{Cell::new(false)};}
    pub(super) fn before_commit(guards: &mut Vec<ProjectionGuard>) -> Result<()> {
        if STALE.replace(false) {
            guards.push(ProjectionGuard {
                key: "conversation.test.absent".into(),
                expected_revision: 1,
            });
        }
        Ok(())
    }
    pub(super) fn after_commit() -> Result<()> {
        if LOST.replace(false) {
            return Err(Error::Persistence(
                "Synthetic lost conversation reply after durable commit".into(),
            ));
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "conversations_tests.rs"]
mod tests;
