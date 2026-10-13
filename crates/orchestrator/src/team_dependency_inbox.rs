//! Bounded, durable ingestion of original dependency-edge events. This changes
//! recipient knowledge only: consumed inputs, admission and native fences remain
//! owned by their existing services.
use super::*;
use crate::artifact_dependencies::{
    self as dependency, DependencySelectionPin, DependencyVersionOperation,
    DependencyVersionReceipt,
};
use codeswitch_storage::EventRecord;

const PREFIX: &str = "team.inbox.dependency-ingestion.v1.";

/// Separate counters from project-stream ingestion. `has_more` is a fresh read;
/// persisted checkpoints always store false. A finished scan is not delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyInboxIngestionView {
    pub revision: u64,
    pub team_id: Uuid,
    pub project_id: Uuid,
    pub edge_id: Uuid,
    pub source_cursor: u64,
    pub routed_updates: u64,
    pub historical_events: u64,
    pub last_disposition: Option<DependencyInboxDisposition>,
    pub has_more: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DependencyInboxDisposition {
    Routed,
    HistoricalPlan,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Checkpoint {
    view: DependencyInboxIngestionView,
    command_id: String,
    source_command_id: Option<Uuid>,
    source_digest: Option<String>,
    update_id: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ChangeKind {
    RequiredInputSelected,
    SelectedProducerSuperseded,
    SelectionReaffirmed,
    RequiredInputWithdrawn,
    RequiredInputInvalidated,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Detail {
    version: u8,
    kind: ChangeKind,
    edge_id: Uuid,
    producer_assignment_id: Uuid,
    producer_assignment_generation: u64,
    consumer_assignment_id: Uuid,
    consumer_assignment_generation: u64,
    previous_command_id: Option<Uuid>,
    previous_selection: Option<DependencySelectionPin>,
    selected: DependencySelectionPin,
    invalidation_reason: Option<dependency::DependencyInvalidationReason>,
    consumption_pins_changed: bool,
    refresh_completed: bool,
    execution_available: bool,
    quiescence_verified: bool,
}
struct Edge {
    id: Uuid,
    producer: Uuid,
    producer_generation: u64,
    consumer: Uuid,
    consumer_generation: u64,
}

impl CoordinatorService {
    /// Read-only authenticated edge progress; never advances ingestion.
    pub fn dependency_inbox_ingestion(
        &self,
        session: &CoreSession,
        team_id: Uuid,
    ) -> Result<Option<DependencyInboxIngestionView>> {
        TeamInboxService::new(&self.store).dependency_ingestion(session, team_id)
    }
}
impl TeamInboxService<'_> {
    pub fn dependency_ingestion(
        &self,
        session: &CoreSession,
        team_id: Uuid,
    ) -> Result<Option<DependencyInboxIngestionView>> {
        core(self.store, session)?;
        let team = required_team(self.store, team_id)?;
        let Some(edge) = edge(&team)? else {
            return Ok(None);
        };
        let mut view = self.dependency_checkpoint(&team, &edge)?.view;
        view.has_more = self.dependency_pending(&edge, view.source_cursor)?;
        core(self.store, session)?;
        Ok(Some(view))
    }
    pub(super) fn dependency_backlog(&self, team: &TeamPlanSnapshot) -> Result<bool> {
        let Some(edge) = edge(team)? else {
            return Ok(false);
        };
        let checkpoint = self.dependency_checkpoint(team, &edge)?;
        self.dependency_pending(&edge, checkpoint.view.source_cursor)
    }
    fn dependency_pending(&self, edge: &Edge, cursor: u64) -> Result<bool> {
        Ok(!self
            .store
            .replay(&dependency::event_domain(edge.id), cursor, 1)
            .map_err(storage_error)?
            .is_empty())
    }
    /// Called by the ordinary continuous pump and context builders via reconcile.
    /// Project and dependency source cursors are independent; each is <=16 events.
    pub(super) fn reconcile_dependencies(
        &self,
        session: &CoreSession,
        team_id: Uuid,
        limit: usize,
    ) -> Result<()> {
        if !(1..=16).contains(&limit) {
            return Err(invalid());
        }
        core(self.store, session)?;
        let team = required_team(self.store, team_id)?;
        let Some(edge) = edge(&team)? else {
            return Ok(());
        };
        let mut checkpoint = self.dependency_checkpoint(&team, &edge)?;
        let events = self
            .store
            .replay(
                &dependency::event_domain(edge.id),
                checkpoint.view.source_cursor,
                limit,
            )
            .map_err(storage_error)?;
        for event in events {
            let execution = core(self.store, session)?;
            let current = required_team(self.store, team_id)?;
            // A plan change cannot splice a source batch into a new generation.
            if current.revision != team.revision {
                return Err(denied("Dependency ingestion plan changed"));
            }
            let receipt = event_receipt(self.store, edge.id, &event)?;
            // A competing exact ingester may have won several checkpoints while
            // this owner recovered an ambiguous commit. Never replay queue work.
            if event.sequence <= checkpoint.view.source_cursor {
                if receipt.record.revision > checkpoint.view.revision {
                    return Err(invalid());
                }
                continue;
            }
            if receipt.record.revision
                != checkpoint
                    .view
                    .revision
                    .checked_add(1)
                    .ok_or_else(invalid)?
                || event.sequence <= checkpoint.view.source_cursor
            {
                return Err(invalid());
            }
            let previous = checkpoint
                .source_command_id
                .map(|id| dependency::read_receipt(self.store, edge.id, id).map_err(|_| invalid()))
                .transpose()?
                .flatten();
            if checkpoint.view.revision != 0 && previous.is_none() {
                return Err(invalid());
            }
            validate_previous(&receipt, previous.as_ref())?;
            let update_id = if matches_team(&receipt, &team, &edge) {
                let update = make_update(self.store, &team, &receipt, previous.as_ref())?;
                let targets = recipients(&team)?
                    .into_iter()
                    .filter(|r| {
                        r.role == InboxRole::Supervisor || r.assignment_id == Some(edge.consumer)
                    })
                    .collect::<Vec<_>>();
                if targets.len() != 2 {
                    return Err(invalid());
                }
                Some(
                    self.route_prepared(session, &team, &execution, update, targets)?
                        .update
                        .update_id,
                )
            } else {
                None
            };
            let mut next = checkpoint.clone();
            next.view.revision = receipt.record.revision;
            next.view.source_cursor = event.sequence;
            next.view.last_disposition = Some(if update_id.is_some() {
                DependencyInboxDisposition::Routed
            } else {
                DependencyInboxDisposition::HistoricalPlan
            });
            if update_id.is_some() {
                next.view.routed_updates = next
                    .view
                    .routed_updates
                    .checked_add(1)
                    .ok_or_else(invalid)?;
            } else {
                next.view.historical_events = next
                    .view
                    .historical_events
                    .checked_add(1)
                    .ok_or_else(invalid)?;
            }
            next.command_id = checkpoint_command(edge.id, event.sequence);
            next.source_command_id = Some(receipt.record.command.command_id);
            next.source_digest = Some(digest(&receipt.record)?);
            next.update_id = update_id;
            // A route may already be durable. Failure here leaves the same source
            // for retry and recovers its original queue positions after restart.
            #[cfg(test)]
            fault("before-checkpoint").map_err(storage_error)?;
            let result = self.store.commit_with_inventory(
                &checkpoint_key(team_id, edge.id),
                checkpoint.view.revision,
                &next.command_id,
                &value(&next)?,
                &[],
                &[],
                &[
                    ProjectionGuard {
                        key: plans::projection_key(team_id),
                        expected_revision: team.revision,
                    },
                    ProjectionGuard {
                        key: crate::execution::KEY.into(),
                        expected_revision: execution.revision,
                    },
                ],
                &CommitInventory::project(&team.project_id.to_string(), 0),
            );
            #[cfg(test)]
            let result = result.and_then(|r| fault("after-checkpoint").map(|_| r));
            core(self.store, session)?;
            if let Err(error) = result {
                let latest = self.dependency_checkpoint(&team, &edge)?;
                if latest.view.source_cursor < event.sequence {
                    return Err(storage_error(error));
                }
                checkpoint = latest;
            } else {
                checkpoint = next;
            }
        }
        core(self.store, session)?;
        Ok(())
    }
    fn dependency_checkpoint(&self, team: &TeamPlanSnapshot, edge: &Edge) -> Result<Checkpoint> {
        let head = dependency::read_head(self.store, edge.id)?;
        let key = checkpoint_key(team.team_id, edge.id);
        let saved = self.store.load_projection(&key).map_err(storage_error)?;
        let latest = self.store.latest_command_id(&key).map_err(storage_error)?;
        let Some(saved) = saved else {
            if latest.is_some() {
                return Err(invalid());
            }
            return Ok(Checkpoint {
                view: DependencyInboxIngestionView {
                    revision: 0,
                    team_id: team.team_id,
                    project_id: team.project_id,
                    edge_id: edge.id,
                    source_cursor: 0,
                    routed_updates: 0,
                    historical_events: 0,
                    last_disposition: None,
                    has_more: false,
                    execution_available: false,
                },
                command_id: String::new(),
                source_command_id: None,
                source_digest: None,
                update_id: None,
            });
        };
        let state: Checkpoint =
            serde_json::from_value(saved.value.clone()).map_err(|_| invalid())?;
        let proof = self
            .store
            .load_command_evidence(&key, &state.command_id)
            .map_err(storage_error)?
            .ok_or_else(invalid)?;
        let source = dependency::read_receipt(
            self.store,
            edge.id,
            state.source_command_id.ok_or_else(invalid)?,
        )?
        .ok_or_else(invalid)?;
        let head = head.ok_or_else(invalid)?;
        if proof.projection != saved.value
            || proof.result.revision != saved.revision
            || !proof.events.is_empty()
            || latest.as_deref() != Some(state.command_id.as_str())
            || state.view.revision != saved.revision
            || state.view.revision == 0
            || state.view.revision != source.record.revision
            || state.view.team_id != team.team_id
            || state.view.project_id != team.project_id
            || state.view.edge_id != edge.id
            || state.view.source_cursor != source.source.event_sequence
            || state.source_digest.as_deref() != Some(digest(&source.record)?.as_str())
            || state.command_id != checkpoint_command(edge.id, state.view.source_cursor)
            || state
                .view
                .routed_updates
                .checked_add(state.view.historical_events)
                != Some(state.view.revision)
            || state.view.execution_available
            || state.view.has_more
            || head.record.revision < state.view.revision
            || head.source.event_sequence < state.view.source_cursor
            || state.view.last_disposition
                != Some(if state.update_id.is_some() {
                    DependencyInboxDisposition::Routed
                } else {
                    DependencyInboxDisposition::HistoricalPlan
                })
        {
            return Err(invalid());
        }
        if let Some(id) = &state.update_id {
            let route = self.route_record(id)?.ok_or_else(invalid)?;
            if route.update.source.command_id != source.source.command_id
                || route.update.source.event_sequence != source.source.event_sequence
            {
                return Err(invalid());
            }
        }
        Ok(state)
    }
}
fn edge(team: &TeamPlanSnapshot) -> Result<Option<Edge>> {
    if team.status != TeamPlanStatus::Approved {
        return Ok(None);
    }
    let approved = team.approved.as_ref().ok_or_else(invalid)?;
    let consumers = approved
        .assignments
        .iter()
        .filter(|a| !a.depends_on.is_empty())
        .collect::<Vec<_>>();
    if consumers.is_empty() {
        return Ok(None);
    }
    if approved.assignments.len() != 2 || consumers.len() != 1 || consumers[0].depends_on.len() != 1
    {
        return Err(invalid());
    }
    let consumer = consumers[0];
    let producer = approved
        .assignments
        .iter()
        .find(|a| a.id == consumer.depends_on[0] && a.id != consumer.id && a.depends_on.is_empty())
        .ok_or_else(invalid)?;
    Ok(Some(Edge {
        id: dependency::consumer_edge_id(
            team.project_id,
            team.team_id,
            consumer.id,
            consumer.generation,
        ),
        producer: producer.id,
        producer_generation: producer.generation,
        consumer: consumer.id,
        consumer_generation: consumer.generation,
    }))
}
fn matches_team(receipt: &DependencyVersionReceipt, team: &TeamPlanSnapshot, edge: &Edge) -> bool {
    let scope = &receipt.record.command.scope;
    team.approved.as_ref().is_some_and(|approved| {
        scope.selection.expected_project_id == team.project_id
            && scope.selection.expected_team_id == team.team_id
            && scope.approved_plan_revision == approved.revision
            && scope.approved_plan_hash == approved.content_hash
            && scope.producer_assignment_id == edge.producer
            && scope.producer_assignment_generation == edge.producer_generation
            && scope.consumer_assignment_id == edge.consumer
            && scope.consumer_assignment_generation == edge.consumer_generation
    })
}
fn event_receipt(
    store: &Store,
    edge: Uuid,
    event: &EventRecord,
) -> Result<DependencyVersionReceipt> {
    let command = event.payload["command"]["commandId"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)?;
    let receipt = dependency::read_receipt(store, edge, command)?.ok_or_else(invalid)?;
    if event.project_id != dependency::event_domain(edge)
        || event.kind != "artifactDependencyChanged"
        || event.id != receipt.source.event_id
        || event.sequence != receipt.source.event_sequence
        || event.payload != value(&receipt.record)?
    {
        return Err(invalid());
    }
    Ok(receipt)
}
fn validate_previous(
    current: &DependencyVersionReceipt,
    previous: Option<&DependencyVersionReceipt>,
) -> Result<()> {
    if current.record.revision == 1 {
        if previous.is_some() {
            return Err(invalid());
        }
    } else {
        let previous = previous.ok_or_else(invalid)?;
        if previous.record.edge_id != current.record.edge_id
            || previous.record.revision.checked_add(1) != Some(current.record.revision)
            || previous.source.event_sequence >= current.source.event_sequence
        {
            return Err(invalid());
        }
        match &current.record.command.operation {
            DependencyVersionOperation::Withdraw { expected }
            | DependencyVersionOperation::Invalidate { expected, .. }
                if expected != &previous.record.selection =>
            {
                return Err(invalid())
            }
            _ => {}
        }
    }
    Ok(())
}
fn detail(
    receipt: &DependencyVersionReceipt,
    previous: Option<&DependencyVersionReceipt>,
) -> Result<Detail> {
    validate_previous(receipt, previous)?;
    let record = &receipt.record;
    let kind = match &record.command.operation {
        DependencyVersionOperation::Select { .. } if previous.is_none() => {
            ChangeKind::RequiredInputSelected
        }
        DependencyVersionOperation::Select { .. }
            if previous
                .is_some_and(|p| p.record.selection.artifact == record.selection.artifact) =>
        {
            ChangeKind::SelectionReaffirmed
        }
        DependencyVersionOperation::Select { .. } => ChangeKind::SelectedProducerSuperseded,
        DependencyVersionOperation::Withdraw { .. } => ChangeKind::RequiredInputWithdrawn,
        DependencyVersionOperation::Invalidate { .. } => ChangeKind::RequiredInputInvalidated,
    };
    let scope = &record.command.scope;
    Ok(Detail {
        version: 1,
        kind,
        edge_id: record.edge_id,
        producer_assignment_id: scope.producer_assignment_id,
        producer_assignment_generation: scope.producer_assignment_generation,
        consumer_assignment_id: scope.consumer_assignment_id,
        consumer_assignment_generation: scope.consumer_assignment_generation,
        previous_command_id: previous.map(|p| p.record.command.command_id),
        previous_selection: previous.map(|p| p.record.selection.clone()),
        selected: record.selection.clone(),
        invalidation_reason: match record.command.operation {
            DependencyVersionOperation::Invalidate { reason, .. } => Some(reason),
            _ => None,
        },
        consumption_pins_changed: false,
        refresh_completed: false,
        execution_available: false,
        quiescence_verified: false,
    })
}
fn title(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::RequiredInputSelected => "Required dependency selected",
        ChangeKind::SelectedProducerSuperseded => "Selected producer version superseded",
        ChangeKind::SelectionReaffirmed => "Dependency selection reaffirmed",
        ChangeKind::RequiredInputWithdrawn => "Required dependency withdrawn",
        ChangeKind::RequiredInputInvalidated => "Required dependency invalidated",
    }
}
fn make_update(
    store: &Store,
    team: &TeamPlanSnapshot,
    receipt: &DependencyVersionReceipt,
    previous: Option<&DependencyVersionReceipt>,
) -> Result<TeamInboxUpdate> {
    let proof = store
        .load_command_evidence(
            &dependency::edge_key(receipt.record.edge_id),
            &receipt.source.command_id,
        )
        .map_err(storage_error)?
        .ok_or_else(invalid)?;
    let event = proof.events.first().ok_or_else(invalid)?;
    let detail = detail(receipt, previous)?;
    let text = serde_json::to_string(&detail).map_err(persist)?;
    if text.len() > MAX_DETAIL {
        return Err(invalid());
    }
    let approved = team.approved.as_ref().ok_or_else(invalid)?;
    let mut update = TeamInboxUpdate {
        update_id: String::new(),
        project_id: team.project_id,
        conversation_id: team.conversation_id,
        team_id: team.team_id,
        approved_plan_revision: approved.revision,
        approved_plan_hash: approved.content_hash.clone(),
        author: InboxAuthor::User,
        source: InboxSourceReference {
            projection_key: dependency::edge_key(receipt.record.edge_id),
            command_id: receipt.source.command_id.clone(),
            revision: receipt.record.revision,
            event_id: event.id.parse().map_err(|_| invalid())?,
            event_sequence: event.sequence,
            event_kind: event.kind.clone(),
            recorded_at: event.recorded_at.clone(),
            event_digest: digest(event)?,
            projection_digest: digest(&proof.projection)?,
        },
        source_detail_scope: InboxSourceDetailScope::RequiredDependency,
        evidence_kind: EvidenceKind::Observed,
        title: title(detail.kind).into(),
        detail: text,
        detail_truncated: false,
        simulation: false,
        instruction: false,
    };
    update.update_id = update_id(&update)?;
    Ok(update)
}
/// Re-authenticate the dependency adapter's exact summary and recipient subset
/// whenever an immutable route is read, including provider evidence retrieval.
pub(super) fn verify_route(store: &Store, route: &RouteRecord) -> Result<()> {
    let update = &route.update;
    if update.source_detail_scope != InboxSourceDetailScope::RequiredDependency {
        return Ok(());
    }
    let d: Detail = serde_json::from_str(&update.detail).map_err(|_| invalid())?;
    let command = update
        .source
        .command_id
        .strip_prefix("artifact-dependency-command:")
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)?;
    let receipt = dependency::read_receipt(store, d.edge_id, command)?.ok_or_else(invalid)?;
    let previous = d
        .previous_command_id
        .map(|id| dependency::read_receipt(store, d.edge_id, id))
        .transpose()?
        .flatten();
    let scope = &receipt.record.command.scope;
    if detail(&receipt, previous.as_ref())? != d
        || update.title != title(d.kind)
        || update.source.projection_key != dependency::edge_key(d.edge_id)
        || update.source.revision != receipt.record.revision
        || update.source.event_id.to_string() != receipt.source.event_id
        || update.source.event_sequence != receipt.source.event_sequence
        || update.source.event_kind != "artifactDependencyChanged"
        || update.author != InboxAuthor::User
        || update.project_id != scope.selection.expected_project_id
        || update.team_id != scope.selection.expected_team_id
        || update.approved_plan_revision != scope.approved_plan_revision
        || update.approved_plan_hash != scope.approved_plan_hash
        || update.detail_truncated
        || route.heads.len() != 2
    {
        return Err(invalid());
    }
    let supervisor = route
        .heads
        .iter()
        .find(|h| h.recipient.role == InboxRole::Supervisor)
        .ok_or_else(invalid)?;
    let consumer = route
        .heads
        .iter()
        .find(|h| h.recipient.role == InboxRole::Worker)
        .ok_or_else(invalid)?;
    if consumer.recipient.assignment_id != Some(d.consumer_assignment_id)
        || consumer.recipient.generation != d.consumer_assignment_generation
        || consumer.recipient.parent_agent_id != Some(supervisor.recipient.agent_id)
        || consumer.recipient.parent_generation != Some(supervisor.recipient.generation)
    {
        return Err(invalid());
    }
    Ok(())
}
/// Reopen the exact original route before exposing its derived change kind.
/// This is observed command provenance, never current input/refresh authority.
pub(crate) fn authenticated_change_kind(
    store: &Store,
    entry: &RecipientInboxEntry,
) -> Result<Option<ChangeKind>> {
    if entry.update.source_detail_scope != InboxSourceDetailScope::RequiredDependency {
        return Ok(None);
    }
    let original = TeamInboxService::new(store).context_entry(&entry.recipient, entry.sequence)?;
    if original.update != entry.update
        || original.recipient != entry.recipient
        || original.update.evidence_kind != EvidenceKind::Observed
    {
        return Err(invalid());
    }
    // context_entry -> route_record -> verify_route re-derives the complete
    // Detail from original edge/previous receipts, including all false flags.
    let detail: Detail = serde_json::from_str(&original.update.detail).map_err(|_| invalid())?;
    Ok(Some(detail.kind))
}
/// context_entry has already authenticated the route and its recipient. Preserve
/// the exact edge domain instead of pretending the source used the project log.
pub(crate) fn source_domain_matches(
    entry: &RecipientInboxEntry,
    event: &EventRecord,
) -> Result<bool> {
    if entry.update.source_detail_scope == InboxSourceDetailScope::RequiredDependency {
        let d: Detail = serde_json::from_str(&entry.update.detail).map_err(|_| invalid())?;
        Ok(event.project_id == dependency::event_domain(d.edge_id))
    } else {
        Ok(event.project_id == entry.recipient.project_id.to_string())
    }
}
fn checkpoint_key(team: Uuid, edge: Uuid) -> String {
    format!("{PREFIX}{team}.{edge}")
}
fn checkpoint_command(edge: Uuid, sequence: u64) -> String {
    format!("team-dependency-inbox.{edge}.{sequence}")
}
#[cfg(test)]
thread_local! { pub(crate) static FAULT: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) }; }
#[cfg(test)]
fn fault(stage: &str) -> codeswitch_storage::Result<()> {
    if FAULT.get() == Some(stage) {
        FAULT.set(None);
        return Err(codeswitch_storage::Error::Io(std::io::Error::other(
            "injected dependency inbox interruption",
        )));
    }
    Ok(())
}
