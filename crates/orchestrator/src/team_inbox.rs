//! Durable evidence fanout for an approved production team. An inbox is not an
//! instruction channel or delivery receipt. Only a later immediate-parent broker
//! may direct work; reading these queues never writes to a provider or cursor.
use crate::{
    execution::{ActionKind, CoreSession, ExecutionAuthority, ExecutionSnapshot},
    native_dispatch::NativeDispatchRecord,
    plans::{self, PlanRegistry, RecordedPlanActor, TeamPlanSnapshot, TeamPlanStatus},
    service::CoordinatorService,
    Error, EvidenceKind, Result,
};
use codeswitch_runner::RunnerScope;
use codeswitch_storage::{
    redact_text, CommandEvidence, CommitInventory, InventoryAttribution, NewEvent, ProjectionGuard,
    ProjectionUpdate, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const MAX_DETAIL: usize = 8192;
const MAX_RECIPIENTS: usize = 3;
const ROUTE_PREFIX: &str = "team.inbox.route.v1.";

#[path = "team_check_inbox.rs"]
pub(crate) mod checks;
#[path = "team_dependency_inbox.rs"]
pub(crate) mod dependency;
pub use checks::CheckInboxDisposition;
pub use dependency::{DependencyInboxDisposition, DependencyInboxIngestionView};

/// Exact immutable native or plan event selected by trusted ingestion code.
/// No arbitrary projection names, actor prose or renderer authority are accepted.
#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TeamUpdateSource {
    ApprovedPlan {
        command_id: String,
        event_id: Uuid,
        event_sequence: u64,
    },
    WorkerObservation {
        run_id: Uuid,
        action_id: Uuid,
        native_revision: u64,
        event_id: Uuid,
        event_sequence: u64,
    },
}

/// Routing commands are constructed by trusted Rust event ingestion only.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteTeamUpdateCommand {
    pub team_id: Uuid,
    pub expected_team_revision: u64,
    pub source: TeamUpdateSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InboxRole {
    Supervisor,
    Worker,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxRecipient {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub team_id: Uuid,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    pub role: InboxRole,
    pub agent_id: Uuid,
    pub generation: u64,
    pub assignment_id: Option<Uuid>,
    pub parent_agent_id: Option<Uuid>,
    pub parent_generation: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum InboxAuthor {
    User,
    Core,
    Worker {
        agent_id: Uuid,
        assignment_id: Uuid,
        generation: u64,
        parent_agent_id: Uuid,
        parent_generation: u64,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxSourceReference {
    pub projection_key: String,
    pub command_id: String,
    pub revision: u64,
    pub event_id: Uuid,
    pub event_sequence: u64,
    pub event_kind: String,
    pub recorded_at: String,
    pub event_digest: String,
    pub projection_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamInboxUpdate {
    pub update_id: String,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub team_id: Uuid,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    pub author: InboxAuthor,
    pub source: InboxSourceReference,
    pub source_detail_scope: InboxSourceDetailScope,
    pub evidence_kind: EvidenceKind,
    pub title: String,
    pub detail: String,
    pub detail_truncated: bool,
    pub simulation: bool,
    /// Always false: a peer observation or approved assignment is evidence,
    /// never permission for the recipient to act or a superior instruction.
    pub instruction: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InboxSourceDetailScope {
    UserApprovedPlan,
    AuthorAndParent,
    RequiredDependency,
    IntegrationCheck,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipientInboxEntry {
    pub sequence: u64,
    pub recipient: InboxRecipient,
    pub update: TeamInboxUpdate,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipientInboxQuery {
    pub recipient: InboxRecipient,
    pub after: Option<String>,
    pub limit: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipientInboxPage {
    pub recipient: InboxRecipient,
    pub revision: u64,
    pub queued_through: u64,
    pub included_through: u64,
    pub provider_accepted_through: u64,
    pub acknowledged_through: u64,
    pub pending_count: u64,
    pub current_authority: bool,
    pub entries: Vec<RecipientInboxEntry>,
    pub next_cursor: Option<String>,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInboxRecipients {
    pub team_id: Uuid,
    pub team_revision: u64,
    pub recipients: Vec<InboxRecipient>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInboxRouteReceipt {
    pub update: TeamInboxUpdate,
    pub positions: Vec<InboxRoutePosition>,
    pub command_id: String,
    pub duplicate: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxRoutePosition {
    pub recipient: InboxRecipient,
    pub sequence: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReconcileTeamInboxRequest {
    pub team_id: Uuid,
    pub max_events: usize,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInboxIngestionIssue {
    pub event_id: String,
    pub event_sequence: u64,
    pub code: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInboxIngestionView {
    pub revision: u64,
    pub team_id: Uuid,
    pub project_id: Uuid,
    pub source_cursor: u64,
    pub inspected_events: u64,
    pub routed_updates: u64,
    pub rejected_events: u64,
    pub last_issue: Option<TeamInboxIngestionIssue>,
    pub has_more: bool,
    pub execution_available: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IngestionRecord {
    view: TeamInboxIngestionView,
    command_id: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Head {
    revision: u64,
    recipient: InboxRecipient,
    queued_through: u64,
    included_through: u64,
    provider_accepted_through: u64,
    acknowledged_through: u64,
    last_update_id: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RouteRecord {
    revision: u64,
    update: TeamInboxUpdate,
    heads: Vec<Head>,
    core_instance: Uuid,
    core_generation: u64,
    team_revision: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    recipient_digest: String,
    after: u64,
    upper: u64,
    core_instance: Uuid,
    core_generation: u64,
}

pub struct TeamInboxService<'a> {
    store: &'a Store,
}
impl CoordinatorService {
    /// Bounded production ingestion; callers schedule subsequent batches while
    /// has_more is true. Source commits remain authoritative if routing waits.
    pub fn reconcile_team_inbox(
        &self,
        session: &CoreSession,
        request: &ReconcileTeamInboxRequest,
    ) -> Result<TeamInboxIngestionView> {
        TeamInboxService::new(&self.store).reconcile(session, request)
    }
    pub fn route_team_update(
        &self,
        session: &CoreSession,
        command: &RouteTeamUpdateCommand,
    ) -> Result<TeamInboxRouteReceipt> {
        TeamInboxService::new(&self.store).route(session, command)
    }
    pub fn team_inbox(
        &self,
        session: &CoreSession,
        query: &RecipientInboxQuery,
    ) -> Result<RecipientInboxPage> {
        TeamInboxService::new(&self.store).recipient_page(session, query)
    }
    pub fn team_inbox_recipients(
        &self,
        session: &CoreSession,
        team_id: Uuid,
    ) -> Result<TeamInboxRecipients> {
        TeamInboxService::new(&self.store).recipients(session, team_id)
    }
}
impl<'a> TeamInboxService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }
    /// Read the authenticated ingestion checkpoint and report committed backlog.
    /// Unlike reconcile, this never routes evidence or advances a cursor.
    pub(crate) fn context_ingestion(
        &self,
        team: &TeamPlanSnapshot,
    ) -> Result<TeamInboxIngestionView> {
        let mut view = self.ingestion(team)?.view;
        view.has_more = !self
            .store
            .replay(&team.project_id.to_string(), view.source_cursor, 1)
            .map_err(storage_error)?
            .is_empty();
        view.has_more |= self.dependency_backlog(team)?;
        Ok(view)
    }
    pub(crate) fn context_queued(&self, recipient: &InboxRecipient) -> Result<u64> {
        validate_recipient(recipient)?;
        Ok(self.head(recipient)?.map_or(0, |h| h.queued_through))
    }
    pub(crate) fn context_entry(
        &self,
        recipient: &InboxRecipient,
        sequence: u64,
    ) -> Result<RecipientInboxEntry> {
        validate_recipient(recipient)?;
        let saved = self
            .store
            .load_projection(&entry_key(recipient, sequence)?)
            .map_err(storage_error)?
            .ok_or_else(invalid)?;
        let entry: RecipientInboxEntry =
            serde_json::from_value(saved.value).map_err(|_| invalid())?;
        let route = self
            .route_record(&entry.update.update_id)?
            .ok_or_else(invalid)?;
        if saved.revision != 1
            || entry.sequence != sequence
            || entry.recipient != *recipient
            || entry.update != route.update
            || !route
                .heads
                .iter()
                .any(|h| h.recipient == *recipient && h.queued_through == sequence)
        {
            return Err(invalid());
        }
        Ok(entry)
    }
    /// Each source has an immutable event/outbox receipt before this scan. Route
    /// commits precede cursor commits; an interrupted cursor retries that exact
    /// source and obtains the original route without allocating queue positions.
    pub fn reconcile(
        &self,
        session: &CoreSession,
        request: &ReconcileTeamInboxRequest,
    ) -> Result<TeamInboxIngestionView> {
        if !(1..=16).contains(&request.max_events) {
            return Err(invalid());
        }
        core(self.store, session)?;
        let team = required_team(self.store, request.team_id)?;
        let key = ingestion_key(team.team_id);
        let mut state = self.ingestion(&team)?;
        let events = self
            .store
            .replay(
                &team.project_id.to_string(),
                state.view.source_cursor,
                request.max_events,
            )
            .map_err(storage_error)?;
        for event in events {
            if event.sequence <= state.view.source_cursor {
                continue;
            }
            let execution = core(self.store, session)?;
            let current_team = required_team(self.store, request.team_id)?;
            let source = match event.kind.as_str() {
                "teamPlanChanged"
                    if event.payload["teamId"] == team.team_id.to_string()
                        && event.payload["operation"] == "approve" =>
                {
                    match (
                        event.payload["commandId"].as_str(),
                        Uuid::parse_str(&event.id),
                    ) {
                        (Some(command), Ok(event_id)) => Some(Ok(TeamUpdateSource::ApprovedPlan {
                            command_id: command.into(),
                            event_id,
                            event_sequence: event.sequence,
                        })),
                        _ => Some(Err("missingSourceIdentity")),
                    }
                }
                "nativeDispatchObserved" => {
                    let run = event.payload["runId"]
                        .as_str()
                        .and_then(|id| id.parse::<Uuid>().ok());
                    match run.and_then(|id| execution.runs.get(&id)) {
                        Some(run)
                            if run
                                .bindings
                                .supervisor
                                .as_ref()
                                .is_some_and(|parent| parent.team_id == team.team_id) =>
                        {
                            match (
                                event.payload["actionId"]
                                    .as_str()
                                    .and_then(|id| id.parse::<Uuid>().ok()),
                                event.payload["revision"].as_u64(),
                                Uuid::parse_str(&event.id),
                            ) {
                                (Some(action_id), Some(native_revision), Ok(event_id)) => {
                                    Some(Ok(TeamUpdateSource::WorkerObservation {
                                        run_id: run.id,
                                        action_id,
                                        native_revision,
                                        event_id,
                                        event_sequence: event.sequence,
                                    }))
                                }
                                _ => Some(Err("invalidSourceIdentity")),
                            }
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            let mut issue = None;
            let mut routed = false;
            if let Some(source) = source {
                match source {
                    Err(code) => issue = Some(code),
                    Ok(source) => match self.route(
                        session,
                        &RouteTeamUpdateCommand {
                            team_id: team.team_id,
                            expected_team_revision: current_team.revision,
                            source,
                        },
                    ) {
                        Ok(_) => routed = true,
                        Err(Error::Permission(_)) => issue = Some("staleHierarchy"),
                        Err(Error::InvalidInput(_) | Error::InvalidState(_)) => {
                            issue = Some("invalidSource")
                        }
                        Err(error) => return Err(error),
                    },
                }
            }
            core(self.store, session)?;
            let previous = state.view.revision;
            state.view.revision = previous.checked_add(1).ok_or_else(invalid)?;
            state.view.source_cursor = event.sequence;
            state.view.inspected_events = state
                .view
                .inspected_events
                .checked_add(1)
                .ok_or_else(invalid)?;
            if routed {
                state.view.routed_updates = state
                    .view
                    .routed_updates
                    .checked_add(1)
                    .ok_or_else(invalid)?;
            }
            if let Some(code) = issue {
                state.view.rejected_events = state
                    .view
                    .rejected_events
                    .checked_add(1)
                    .ok_or_else(invalid)?;
                state.view.last_issue = Some(TeamInboxIngestionIssue {
                    event_id: event.id,
                    event_sequence: event.sequence,
                    code: code.into(),
                });
            }
            state.command_id = format!("team-inbox-ingest.{}.{}", team.team_id, event.sequence);
            // No progress event: scanning our own progress events would create
            // an endless stream. The original command receipt authenticates this
            // bounded checkpoint, and each routed update has its own outbox.
            #[cfg(test)]
            fixture_fault("before-ingestion-checkpoint").map_err(storage_error)?;
            let result = self.store.commit_with_inventory(
                &key,
                previous,
                &state.command_id,
                &value(&state)?,
                &[],
                &[],
                &[
                    ProjectionGuard {
                        key: plans::projection_key(team.team_id),
                        expected_revision: current_team.revision,
                    },
                    ProjectionGuard {
                        key: crate::execution::KEY.into(),
                        expected_revision: execution.revision,
                    },
                ],
                &CommitInventory::project(&team.project_id.to_string(), 0),
            );
            if let Err(error) = result {
                let latest = self.ingestion(&current_team)?;
                if latest.view.source_cursor >= event.sequence {
                    state = latest;
                } else {
                    return Err(storage_error(error));
                }
            }
            core(self.store, session)?;
        }
        self.reconcile_dependencies(session, request.team_id, request.max_events)?;
        let mut view = self.ingestion(&team)?.view;
        view.has_more = !self
            .store
            .replay(&team.project_id.to_string(), view.source_cursor, 1)
            .map_err(storage_error)?
            .is_empty();
        view.has_more |= self.dependency_backlog(&required_team(self.store, request.team_id)?)?;
        core(self.store, session)?;
        Ok(view)
    }
    fn ingestion(&self, team: &TeamPlanSnapshot) -> Result<IngestionRecord> {
        let key = ingestion_key(team.team_id);
        let Some(saved) = self.store.load_projection(&key).map_err(storage_error)? else {
            return Ok(IngestionRecord {
                view: TeamInboxIngestionView {
                    revision: 0,
                    team_id: team.team_id,
                    project_id: team.project_id,
                    source_cursor: 0,
                    inspected_events: 0,
                    routed_updates: 0,
                    rejected_events: 0,
                    last_issue: None,
                    has_more: false,
                    execution_available: false,
                },
                command_id: String::new(),
            });
        };
        let record: IngestionRecord =
            serde_json::from_value(saved.value.clone()).map_err(|_| invalid())?;
        let proof = self
            .store
            .load_command_evidence(&key, &record.command_id)
            .map_err(storage_error)?
            .ok_or_else(invalid)?;
        if proof.projection != saved.value
            || proof.result.revision != saved.revision
            || !proof.events.is_empty()
            || record.view.revision != saved.revision
            || record.view.team_id != team.team_id
            || record.view.project_id != team.project_id
            || record.view.execution_available
            || record.view.has_more
            || record.view.source_cursor == 0
        {
            return Err(invalid());
        }
        Ok(record)
    }
    pub fn recipients(&self, session: &CoreSession, team_id: Uuid) -> Result<TeamInboxRecipients> {
        core(self.store, session)?;
        let team = required_team(self.store, team_id)?;
        let recipients = recipients(&team)?;
        core(self.store, session)?;
        Ok(TeamInboxRecipients {
            team_id,
            team_revision: team.revision,
            recipients,
        })
    }

    /// One atomic idempotent routing step. The event's order in the source log
    /// is retained separately from queue order; late observations are not lost.
    pub fn route(
        &self,
        session: &CoreSession,
        command: &RouteTeamUpdateCommand,
    ) -> Result<TeamInboxRouteReceipt> {
        let execution = core(self.store, session)?;
        let team = required_team(self.store, command.team_id)?;
        if team.revision != command.expected_team_revision {
            return Err(Error::StaleRevision {
                expected: command.expected_team_revision,
                actual: team.revision,
            });
        }
        let recipients = recipients(&team)?;
        let update = source_update(self.store, &execution, &team, &command.source)?;
        self.route_prepared(session, &team, &execution, update, recipients)
    }
    /// Private shared atomic writer. Only authenticated source adapters construct
    /// its update and exact recipient subset; no caller-supplied detail is used.
    fn route_prepared(
        &self,
        session: &CoreSession,
        team: &TeamPlanSnapshot,
        execution: &ExecutionSnapshot,
        update: TeamInboxUpdate,
        recipients: Vec<InboxRecipient>,
    ) -> Result<TeamInboxRouteReceipt> {
        if let Some(record) = self.route_record(&update.update_id)? {
            validate_duplicate(&record, &update, &recipients)?;
            core(self.store, session)?;
            return Ok(receipt(record, true));
        }
        let mut heads = vec![];
        let mut updates = vec![];
        for recipient in recipients {
            let old = self.head(&recipient)?;
            let previous = old.as_ref().map_or(0, |head| head.revision);
            let sequence = old
                .as_ref()
                .map_or(0, |head| head.queued_through)
                .checked_add(1)
                .ok_or_else(invalid)?;
            let head = Head {
                revision: previous.checked_add(1).ok_or_else(invalid)?,
                recipient: recipient.clone(),
                queued_through: sequence,
                included_through: 0,
                provider_accepted_through: 0,
                acknowledged_through: 0,
                last_update_id: update.update_id.clone(),
            };
            let entry = RecipientInboxEntry {
                sequence,
                recipient: recipient.clone(),
                update: update.clone(),
            };
            updates.push(ProjectionUpdate {
                key: head_key(&recipient)?,
                expected_revision: previous,
                value: value(&head)?,
            });
            updates.push(ProjectionUpdate {
                key: entry_key(&recipient, sequence)?,
                expected_revision: 0,
                value: value(&entry)?,
            });
            heads.push(head);
        }
        let record = RouteRecord {
            revision: 1,
            update,
            heads,
            core_instance: session.instance(),
            core_generation: session.generation(),
            team_revision: team.revision,
        };
        let key = route_key(&record.update.update_id);
        let command_id = route_command(&record.update.update_id);
        #[cfg(test)]
        fixture_fault("before-route-commit").map_err(storage_error)?;
        // Inbox detail is inline. Source command/event IDs are provenance, not
        // new ownership of the source records or their physical resources.
        let mut inventory = CommitInventory::project(&record.update.project_id.to_string(), 1);
        for update in &updates {
            inventory.companions.insert(
                update.key.clone(),
                InventoryAttribution::project(record.update.project_id.to_string()),
            );
        }
        let result = self.store.commit_with_inventory(
            &key,
            0,
            &command_id,
            &value(&record)?,
            &[NewEvent::new(
                record.update.project_id.to_string(),
                "teamInboxUpdateRouted",
                value(&record)?,
            )],
            &updates,
            &[
                ProjectionGuard {
                    key: plans::projection_key(team.team_id),
                    expected_revision: team.revision,
                },
                ProjectionGuard {
                    key: crate::execution::KEY.into(),
                    expected_revision: execution.revision,
                },
            ],
            &inventory,
        );
        #[cfg(test)]
        let result = result.and_then(|result| fixture_fault("after-route-commit").map(|_| result));
        core(self.store, session)?;
        match result {
            Ok(result) => Ok(receipt(record, result.duplicate)),
            Err(error) => {
                // A concurrent identical route or lost acknowledgment can only
                // return the immutable winner; never append another queue item.
                if let Some(saved) = self.route_record(&record.update.update_id)? {
                    validate_duplicate(
                        &saved,
                        &record.update,
                        &record
                            .heads
                            .iter()
                            .map(|h| h.recipient.clone())
                            .collect::<Vec<_>>(),
                    )?;
                    return Ok(receipt(saved, true));
                }
                Err(storage_error(error))
            }
        }
    }

    pub fn recipient_page(
        &self,
        session: &CoreSession,
        query: &RecipientInboxQuery,
    ) -> Result<RecipientInboxPage> {
        core(self.store, session)?;
        validate_recipient(&query.recipient)?;
        if !(1..=16).contains(&query.limit) || query.after.as_ref().is_some_and(|c| c.len() > 1024)
        {
            return Err(invalid());
        }
        let team = required_team(self.store, query.recipient.team_id)?;
        let current = recipients(&team).is_ok_and(|current| current.contains(&query.recipient));
        let head = self.head(&query.recipient)?;
        if head.is_none() && !current {
            return Err(denied("Unknown historical recipient"));
        }
        let queued = head.as_ref().map_or(0, |h| h.queued_through);
        let cursor: Option<Cursor> = query
            .after
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| invalid())?;
        let identity = digest(&query.recipient)?;
        if cursor.as_ref().is_some_and(|c| {
            c.recipient_digest != identity
                || c.core_instance != session.instance()
                || c.core_generation != session.generation()
                || c.after >= c.upper
                || c.upper > queued
        }) {
            return Err(denied(
                "Inbox cursor belongs to another recipient, snapshot or core",
            ));
        }
        let after = cursor.as_ref().map_or(0, |c| c.after);
        let upper = cursor.as_ref().map_or(queued, |c| c.upper);
        let end = after.saturating_add(query.limit as u64).min(upper);
        let mut entries = vec![];
        for sequence in after + 1..=end {
            let saved = self
                .store
                .load_projection(&entry_key(&query.recipient, sequence)?)
                .map_err(storage_error)?
                .ok_or_else(invalid)?;
            let entry: RecipientInboxEntry =
                serde_json::from_value(saved.value).map_err(|_| invalid())?;
            let route = self
                .route_record(&entry.update.update_id)?
                .ok_or_else(invalid)?;
            if saved.revision != 1
                || entry.sequence != sequence
                || entry.recipient != query.recipient
                || entry.update != route.update
                || !route
                    .heads
                    .iter()
                    .any(|h| h.recipient == entry.recipient && h.queued_through == sequence)
            {
                return Err(invalid());
            }
            entries.push(entry);
        }
        core(self.store, session)?;
        let newest_team = required_team(self.store, query.recipient.team_id)?;
        let current_authority = current && newest_team.revision == team.revision;
        let next_cursor = if end < upper {
            Some(
                serde_json::to_string(&Cursor {
                    recipient_digest: identity,
                    after: end,
                    upper,
                    core_instance: session.instance(),
                    core_generation: session.generation(),
                })
                .map_err(persist)?,
            )
        } else {
            None
        };
        let delivery = crate::team_context::delivery_progress(self.store, &query.recipient)?;
        if delivery.included_through > queued {
            return Err(invalid());
        }
        Ok(RecipientInboxPage {
            recipient: query.recipient.clone(),
            revision: head.as_ref().map_or(0, |h| h.revision),
            queued_through: queued,
            included_through: delivery.included_through,
            provider_accepted_through: delivery.provider_accepted_through,
            acknowledged_through: delivery.acknowledged_through,
            pending_count: queued - delivery.included_through,
            current_authority,
            entries,
            next_cursor,
            execution_available: false,
        })
    }

    fn head(&self, recipient: &InboxRecipient) -> Result<Option<Head>> {
        let Some(saved) = self
            .store
            .load_projection(&head_key(recipient)?)
            .map_err(storage_error)?
        else {
            return Ok(None);
        };
        let head: Head = serde_json::from_value(saved.value).map_err(|_| invalid())?;
        if head.revision != saved.revision
            || head.recipient != *recipient
            || head.queued_through == 0
            || head.included_through != 0
            || head.provider_accepted_through != 0
            || head.acknowledged_through != 0
        {
            return Err(invalid());
        }
        let route = self
            .route_record(&head.last_update_id)?
            .ok_or_else(invalid)?;
        if !route.heads.contains(&head) {
            return Err(invalid());
        }
        Ok(Some(head))
    }
    fn route_record(&self, id: &str) -> Result<Option<RouteRecord>> {
        if !is_digest(id) {
            return Err(invalid());
        }
        let Some(saved) = self
            .store
            .load_projection(&route_key(id))
            .map_err(storage_error)?
        else {
            return Ok(None);
        };
        let record: RouteRecord =
            serde_json::from_value(saved.value.clone()).map_err(|_| invalid())?;
        let proof = self
            .store
            .load_command_evidence(&route_key(id), &route_command(id))
            .map_err(storage_error)?
            .ok_or_else(invalid)?;
        if saved.revision != 1
            || record.revision != 1
            || record.update.update_id != id
            || proof.projection != saved.value
            || proof.result.revision != 1
            || proof.events.len() != 1
            || proof.events[0].kind != "teamInboxUpdateRouted"
            || proof.events[0].project_id != record.update.project_id.to_string()
            || proof.events[0].payload != saved.value
            || record.update.simulation
            || record.update.instruction
            || record.heads.is_empty()
            || record.heads.len() > MAX_RECIPIENTS
            || record.update.detail.len() > MAX_DETAIL
        {
            return Err(invalid());
        }
        let expected_id = update_id(&record.update)?;
        if expected_id != id {
            return Err(invalid());
        }
        if record.update.source_detail_scope == InboxSourceDetailScope::IntegrationCheck {
            checks::verify_route(self.store, &record)?;
        } else {
            if record.update.author == InboxAuthor::Core {
                return Err(invalid());
            }
            verify_source(self.store, &record.update.source)?;
            dependency::verify_route(self.store, &record)?;
        }
        for head in &record.heads {
            validate_recipient(&head.recipient)?;
            if head.recipient.project_id != record.update.project_id
                || head.recipient.team_id != record.update.team_id
                || head.recipient.conversation_id != record.update.conversation_id
                || head.recipient.approved_plan_hash != record.update.approved_plan_hash
                || head.recipient.approved_plan_revision != record.update.approved_plan_revision
                || head.last_update_id != id
                || head.revision != head.queued_through
                || head.revision == 0
                || head.included_through != 0
                || head.provider_accepted_through != 0
                || head.acknowledged_through != 0
            {
                return Err(invalid());
            }
        }
        Ok(Some(record))
    }
}

fn recipients(team: &TeamPlanSnapshot) -> Result<Vec<InboxRecipient>> {
    let approved = team
        .approved
        .as_ref()
        .filter(|_| team.status == TeamPlanStatus::Approved)
        .ok_or_else(|| denied("A current approved production team is required"))?;
    let base = InboxRecipient {
        project_id: team.project_id,
        conversation_id: team.conversation_id,
        team_id: team.team_id,
        approved_plan_revision: approved.revision,
        approved_plan_hash: approved.content_hash.clone(),
        role: InboxRole::Supervisor,
        agent_id: team.supervisor_id,
        generation: team.supervisor_generation,
        assignment_id: None,
        parent_agent_id: None,
        parent_generation: None,
    };
    let mut result = vec![base.clone()];
    for assignment in &approved.assignments {
        result.push(InboxRecipient {
            role: InboxRole::Worker,
            agent_id: assignment.worker_id,
            generation: assignment.generation,
            assignment_id: Some(assignment.id),
            parent_agent_id: Some(team.supervisor_id),
            parent_generation: Some(team.supervisor_generation),
            ..base.clone()
        });
    }
    if result.len() > MAX_RECIPIENTS {
        return Err(invalid());
    }
    result.sort_by_key(|r| r.agent_id);
    for recipient in &result {
        validate_recipient(recipient)?;
    }
    if result.windows(2).any(|r| r[0].agent_id == r[1].agent_id) {
        return Err(invalid());
    }
    Ok(result)
}

fn source_update(
    store: &Store,
    execution: &ExecutionSnapshot,
    team: &TeamPlanSnapshot,
    source: &TeamUpdateSource,
) -> Result<TeamInboxUpdate> {
    let approved = team.approved.as_ref().ok_or_else(invalid)?;
    let (key, command, expected_event, sequence, expected_revision) = match source {
        TeamUpdateSource::ApprovedPlan {
            command_id,
            event_id,
            event_sequence,
        } => {
            if command_id.is_empty() || command_id.len() > 128 {
                return Err(invalid());
            }
            (
                plans::projection_key(team.team_id),
                command_id.clone(),
                *event_id,
                *event_sequence,
                team.revision,
            )
        }
        TeamUpdateSource::WorkerObservation {
            run_id,
            action_id,
            native_revision,
            event_id,
            event_sequence,
        } => {
            if run_id.is_nil() || action_id.is_nil() || *native_revision == 0 {
                return Err(invalid());
            }
            let run = execution.runs.get(run_id).ok_or_else(invalid)?;
            let action = run.actions.get(action_id).ok_or_else(invalid)?;
            let dispatch = action.dispatch_id.ok_or_else(invalid)?;
            (
                format!("native.dispatch.v1.{run_id}.{action_id}"),
                format!("native-observation.{dispatch}.{native_revision}"),
                *event_id,
                *event_sequence,
                *native_revision,
            )
        }
    };
    if expected_event.is_nil() || sequence == 0 {
        return Err(invalid());
    }
    let proof = store
        .load_command_evidence(&key, &command)
        .map_err(storage_error)?
        .ok_or_else(invalid)?;
    let event = exact_event(
        &proof,
        expected_event,
        sequence,
        expected_revision,
        team.project_id,
    )?;
    let (author, title, detail): (InboxAuthor, String, String) = match source {
        TeamUpdateSource::ApprovedPlan { .. } => {
            let original: TeamPlanSnapshot =
                serde_json::from_value(proof.projection["snapshot"].clone())
                    .map_err(|_| invalid())?;
            if original != *team
                || event.kind != "teamPlanChanged"
                || event.payload["operation"] != "approve"
                || event.payload["simulation"] != false
                || event.payload["teamId"] != team.team_id.to_string()
                || event.payload["provenance"] != value(&team.last_change)?
                || team.last_change.actor != RecordedPlanActor::User
            {
                return Err(invalid());
            }
            (InboxAuthor::User, "Approved team assignments".into(), "The user approved the exact recorded plan. Assignment descriptions are declared work; this event grants no execution or spending permission.".into())
        }
        TeamUpdateSource::WorkerObservation {
            run_id,
            action_id,
            native_revision,
            ..
        } => {
            let record: NativeDispatchRecord =
                serde_json::from_value(proof.projection.clone()).map_err(|_| invalid())?;
            let run = &execution.runs[run_id];
            let action = &run.actions[action_id];
            let parent = run.bindings.supervisor.as_ref().ok_or_else(invalid)?;
            let assignment = approved
                .assignments
                .iter()
                .find(|a| a.id == run.bindings.assignment_id)
                .ok_or_else(invalid)?;
            if parent.team_id != team.team_id
                || parent.generation != team.supervisor_generation
                || parent.approved_plan_revision != approved.revision
                || assignment.generation != run.bindings.assignment_generation
                || assignment.provider != run.bindings.connection.provider
                || action.kind != ActionKind::ModelAttempt
                || action.dispatch_id != Some(record.binding.dispatch_id)
                || record.binding.run_id != *run_id
                || record.binding.action_id != *action_id
                || record.revision != *native_revision
                || record.binding.runner_instance != run.bindings.runner_instance
                || record.binding.core_generation != run.lease.admitted_core_generation
                || record.binding.scope
                    != (RunnerScope::ProjectWriter {
                        generation: run.lease.generation,
                    })
                || record.project_id != team.project_id.to_string()
                || record.effects != "unknown"
                || event.kind != "nativeDispatchObserved"
                || event.payload["simulation"] != false
                || event.payload["evidenceKind"] != "observed"
                || event.payload["runId"] != run_id.to_string()
                || event.payload["actionId"] != action_id.to_string()
                || event.payload["dispatchId"] != record.binding.dispatch_id.to_string()
                || event.payload["revision"] != *native_revision
            {
                return Err(invalid());
            }
            let previous = if *native_revision == 1 {
                String::new()
            } else {
                let proof = store
                    .load_command_evidence(
                        &key,
                        &format!(
                            "native-observation.{}.{}",
                            record.binding.dispatch_id,
                            native_revision - 1
                        ),
                    )
                    .map_err(storage_error)?
                    .ok_or_else(invalid)?;
                let previous: NativeDispatchRecord =
                    serde_json::from_value(proof.projection).map_err(|_| invalid())?;
                if previous.binding != record.binding || previous.revision + 1 != *native_revision {
                    return Err(invalid());
                }
                previous.last_observation_digest
            };
            let mut original = record.clone();
            original.last_observation_digest = previous;
            if digest(&(&event.payload["kind"], &event.payload["payload"], &original))?
                != record.last_observation_digest
            {
                return Err(invalid());
            }
            if event.payload["kind"] == "workerInputRequested"
                || event.payload["kind"] == "workerInputAwaitingUser"
            {
                crate::native_dispatch::questions::validate(&event.payload["payload"])?;
                let waiting = event.payload["kind"] == "workerInputAwaitingUser";
                if record.stop_requested == waiting
                    || (waiting
                        && (event.payload["payload"]["content"] != "fullSafe"
                            || event.payload["payload"]["secretQuestionCount"] != 0))
                {
                    return Err(invalid());
                }
            }
            (
                InboxAuthor::Worker {
                    agent_id: assignment.worker_id,
                    assignment_id: assignment.id,
                    generation: assignment.generation,
                    parent_agent_id: team.supervisor_id,
                    parent_generation: team.supervisor_generation,
                },
                "Recorded worker activity".into(),
                compact_observation(event.payload["kind"].as_str().ok_or_else(invalid)?)?.into(),
            )
        }
    };
    let detail = redact_text(&detail);
    let detail_truncated = detail.len() > MAX_DETAIL;
    let detail = truncate(detail, MAX_DETAIL);
    let reference = InboxSourceReference {
        projection_key: key,
        command_id: command,
        revision: expected_revision,
        event_id: expected_event,
        event_sequence: sequence,
        event_kind: event.kind.clone(),
        recorded_at: event.recorded_at.clone(),
        event_digest: digest(event)?,
        projection_digest: digest(&proof.projection)?,
    };
    let mut update = TeamInboxUpdate {
        update_id: String::new(),
        project_id: team.project_id,
        conversation_id: team.conversation_id,
        team_id: team.team_id,
        approved_plan_revision: approved.revision,
        approved_plan_hash: approved.content_hash.clone(),
        author,
        source: reference,
        source_detail_scope: match source {
            TeamUpdateSource::ApprovedPlan { .. } => InboxSourceDetailScope::UserApprovedPlan,
            TeamUpdateSource::WorkerObservation { .. } => InboxSourceDetailScope::AuthorAndParent,
        },
        evidence_kind: EvidenceKind::Observed,
        title,
        detail,
        detail_truncated,
        simulation: false,
        instruction: false,
    };
    update.update_id = update_id(&update)?;
    Ok(update)
}

fn verify_source(store: &Store, source: &InboxSourceReference) -> Result<()> {
    let proof = store
        .load_command_evidence(&source.projection_key, &source.command_id)
        .map_err(storage_error)?
        .ok_or_else(invalid)?;
    if proof.result.revision != source.revision
        || proof.events.len() != 1
        || digest(&proof.projection)? != source.projection_digest
        || digest(&proof.events[0])? != source.event_digest
        || proof.events[0].id != source.event_id.to_string()
        || proof.events[0].sequence != source.event_sequence
        || proof.events[0].kind != source.event_kind
    {
        return Err(invalid());
    }
    Ok(())
}
fn exact_event(
    proof: &CommandEvidence,
    id: Uuid,
    sequence: u64,
    revision: u64,
    project: Uuid,
) -> Result<&codeswitch_storage::EventRecord> {
    if proof.result.revision != revision
        || proof.events.len() != 1
        || proof.result.first_sequence != Some(sequence)
        || proof.result.last_sequence != Some(sequence)
    {
        return Err(invalid());
    }
    let event = &proof.events[0];
    if event.id != id.to_string()
        || event.sequence != sequence
        || event.project_id != project.to_string()
    {
        return Err(invalid());
    }
    Ok(event)
}
fn validate_duplicate(
    record: &RouteRecord,
    update: &TeamInboxUpdate,
    recipients: &[InboxRecipient],
) -> Result<()> {
    if record.update != *update
        || record
            .heads
            .iter()
            .map(|h| &h.recipient)
            .collect::<Vec<_>>()
            != recipients.iter().collect::<Vec<_>>()
    {
        return Err(invalid());
    }
    Ok(())
}
fn receipt(record: RouteRecord, duplicate: bool) -> TeamInboxRouteReceipt {
    TeamInboxRouteReceipt {
        command_id: route_command(&record.update.update_id),
        update: record.update,
        positions: record
            .heads
            .into_iter()
            .map(|h| InboxRoutePosition {
                recipient: h.recipient,
                sequence: h.queued_through,
            })
            .collect(),
        duplicate,
    }
}
fn validate_recipient(recipient: &InboxRecipient) -> Result<()> {
    if recipient.team_id.is_nil()
        || recipient.project_id.is_nil()
        || recipient.conversation_id.is_nil()
        || recipient.agent_id.is_nil()
        || recipient.generation == 0
        || recipient.approved_plan_revision == 0
        || !is_digest(&recipient.approved_plan_hash)
    {
        return Err(invalid());
    }
    match recipient.role {
        InboxRole::Supervisor
            if recipient.assignment_id.is_none()
                && recipient.parent_agent_id.is_none()
                && recipient.parent_generation.is_none() =>
        {
            Ok(())
        }
        InboxRole::Worker
            if recipient.assignment_id.is_some_and(|id| !id.is_nil())
                && recipient
                    .parent_agent_id
                    .is_some_and(|id| !id.is_nil() && id != recipient.agent_id)
                && recipient
                    .parent_generation
                    .is_some_and(|generation| generation > 0) =>
        {
            Ok(())
        }
        _ => Err(invalid()),
    }
}
fn required_team(store: &Store, team_id: Uuid) -> Result<TeamPlanSnapshot> {
    if team_id.is_nil() {
        return Err(invalid());
    }
    PlanRegistry::new(store)
        .snapshot(team_id)?
        .ok_or_else(invalid)
}
fn core(store: &Store, session: &CoreSession) -> Result<ExecutionSnapshot> {
    let state = ExecutionAuthority::new(store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
    {
        return Err(denied("Inbox operation belongs to a fenced core"));
    }
    Ok(state)
}
fn update_id(update: &TeamInboxUpdate) -> Result<String> {
    digest(&(
        1u8,
        update.team_id,
        update.approved_plan_revision,
        &update.approved_plan_hash,
        &update.source,
    ))
}
fn route_key(id: &str) -> String {
    format!("{ROUTE_PREFIX}{id}")
}
fn ingestion_key(team_id: Uuid) -> String {
    format!("team.inbox.ingestion.v1.{team_id}")
}
fn compact_observation(kind: &str) -> Result<&'static str> {
    Ok(match kind {
        "dispatchPrepared" | "frameQueued" => "A worker turn was prepared or queued. This does not prove provider delivery.",
        "processStarted" => "The worker runtime started. Repository effects remain unvalidated.",
        "childInputWritten" => "A native input-write observation was recorded. Recipient inbox delivery remains unverified.",
        "providerAccepted" | "inputEchoed" => "The provider reported an input observation. This does not acknowledge any inbox update.",
        "providerObserved" => "Worker activity was recorded. Provider output and claims require scoped retrieval and independent validation.",
        "processTerminal" => "The worker runtime ended. Repository effects remain unknown until independently checked.",
        "stderrObserved" => "The runtime produced diagnostic output. Detailed source content is restricted to its author and immediate parent.",
        "transportFault" | "requestFailed" | "unsupportedNativeEvent" => "A worker runtime fault or unsupported event was recorded.",
        "workerInputAwaitingUser" => "A worker input request was observed on its original owner. Only explicit User input may answer it while current authority and the original deadline remain valid. This historical evidence cannot submit an answer.",
        "workerInputRequested" => "A worker input request was observed. No answer was sent; Stop was requested for the original worker; reconciliation remains required. Scoped source details may be unavailable.",
        "workerInputRequestCleared" => "The native runtime cleared an input request. This is not evidence of an answer, delivery or quiescence.",
        "approvalBlocked" | "toolRequestObserved" | "toolResponseWritten" | "toolRequestResolved" => "A native tool-approval observation was recorded. No peer permission is granted.",
        "nativeControlObserved" | "sessionOpened" | "sessionInitialized" | "userStopRequested" | "executionStopRequested" | "observationPersistenceStopRequested"
        | "toolDecisionPersistenceStopRequested" | "userToolStopRequested" | "unsentToolRequestInvalidated" => "A worker lifecycle observation was recorded. This does not prove process quiescence.",
        _ => return Err(denied("This native observation kind has no reviewed team summary")),
    })
}
fn route_command(id: &str) -> String {
    format!("team-inbox-route.{id}")
}
fn head_key(recipient: &InboxRecipient) -> Result<String> {
    Ok(format!(
        "team.inbox.recipient.v1.{}.head",
        digest(recipient)?
    ))
}
fn entry_key(recipient: &InboxRecipient, sequence: u64) -> Result<String> {
    Ok(format!(
        "team.inbox.recipient.v1.{}.item.{sequence:020}",
        digest(recipient)?
    ))
}
fn truncate(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}
fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persist)
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn is_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit())
}
fn invalid() -> Error {
    Error::InvalidState("Inbox source, routing identity or stored evidence is inconsistent".into())
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn storage_error(error: codeswitch_storage::Error) -> Error {
    match error {
        codeswitch_storage::Error::IntegrityFailed
        | codeswitch_storage::Error::Json(_)
        | codeswitch_storage::Error::IdempotencyConflict => invalid(),
        codeswitch_storage::Error::RevisionConflict { expected, actual }
        | codeswitch_storage::Error::GuardConflict {
            expected, actual, ..
        } => Error::StaleRevision { expected, actual },
        other => persist(other),
    }
}

#[cfg(test)]
thread_local! { static FIXTURE_FAULT: std::cell::RefCell<Option<&'static str>> = const { std::cell::RefCell::new(None) }; }
#[cfg(test)]
fn fixture_fault(stage: &str) -> codeswitch_storage::Result<()> {
    FIXTURE_FAULT.with(|fault| {
        if fault
            .borrow()
            .as_ref()
            .is_some_and(|expected| *expected == stage)
        {
            fault.borrow_mut().take();
            Err(codeswitch_storage::Error::Io(std::io::Error::other(
                "injected inbox persistence interruption",
            )))
        } else {
            Ok(())
        }
    })
}
#[cfg(test)]
#[path = "team_inbox_tests.rs"]
mod tests;
