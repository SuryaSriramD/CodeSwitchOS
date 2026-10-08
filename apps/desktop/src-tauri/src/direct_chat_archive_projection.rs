//! Native-only projection of one authorized archive observation. Operation
//! identities survive unavailable/redacted content. This is not a v1 renderer
//! ConversationViewState: that DTO cannot express an unresolved active owner.
use super::*;
use codeswitch_orchestrator::ordinary_history::{
    OrdinaryHistoryContent, OrdinaryHistoryRequest, OrdinaryHistoryView,
};
use codeswitch_storage::ordinary_archive::{
    ArchiveActiveTurnView, ArchiveRecordRead, ExactRequestRead, ProtectedRequestRecord,
    RecoveryReason, RequestProvenance,
};

#[cfg(test)]
#[path = "direct_chat_archive_projection_tests.rs"]
mod tests;

const MAX_PAGE: usize = 100;
const MAX_CURSOR: usize = 8192;

#[derive(Debug)]
pub(crate) enum ProjectionRecovery {
    Archive(RecoveryReason),
    ReadUnavailable,
    InvalidContent,
    InconsistentObservation,
    ResponseBudgetExceeded,
}
pub(crate) enum Observation<T> {
    Available(T),
    RecoveryRequired(ProjectionRecovery),
}
pub(crate) enum RequestContent {
    Turn(Box<Turn>),
    Redacted,
}
/// A request UUID is the native exact query, not a reusable send identity. Even
/// RequestNotOccupied stays recovery-only; there is deliberately no Fresh arm.
pub(crate) struct RequestObservation {
    pub request_id: Uuid,
    pub identity: Option<RequestIdentity>,
    pub provenance: Option<RequestProvenance>,
    pub content: Observation<RequestContent>,
}
/// identity=None is an authenticated saved active-pointer observation. It is
/// never inferred from phase/page absence and never releases a live writer.
pub(crate) struct ActiveObservation {
    pub identity: Option<RequestIdentity>,
    pub request: Option<RequestObservation>,
    pub epoch: Uuid,
    pub lifecycle_revision: u64,
    pub revision: u64,
}
/// Header turns are always empty. The page is separately bounded and newest
/// first; it is never reassembled into a complete legacy Conversation/Journal.
pub(crate) struct HistoryWindow {
    pub header: Conversation,
    pub latest_turn: Option<Turn>,
    pub closed_turns: Vec<Turn>,
    pub through_ordinal: u64,
    pub next_cursor: Option<String>,
    pub epoch: Uuid,
    pub lifecycle_revision: u64,
    pub conversation_revision: u64,
    pub redaction_generation: u64,
    pub page_size: usize,
}
pub(crate) struct NativeArchiveProjection {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub active: Observation<ActiveObservation>,
    /// None only means the caller did not ask for an exact request.
    pub requested: Option<RequestObservation>,
    pub history: Observation<HistoryWindow>,
}
struct Budget(usize);
impl Budget {
    fn take(&mut self, size: usize) -> bool {
        if let Some(remaining) = self.0.checked_sub(size) {
            self.0 = remaining;
            true
        } else {
            false
        }
    }
}
fn recovery<T>(reason: ProjectionRecovery) -> Observation<T> {
    Observation::RecoveryRequired(reason)
}
fn scope(identity: &RequestIdentity, project: Uuid, conversation: Uuid, request: Uuid) -> bool {
    identity.validate().is_ok()
        && identity.project_id == project
        && identity.conversation_id == conversation
        && identity.request_id == request
}
fn exact(
    query: &OrdinaryHistoryRequest,
    request_id: Uuid,
    expected: Option<&RequestIdentity>,
    read: Option<codeswitch_orchestrator::Result<ExactRequestRead>>,
    budget: &mut Budget,
) -> RequestObservation {
    let mut observation = RequestObservation {
        request_id,
        identity: expected.cloned(),
        provenance: None,
        content: recovery(ProjectionRecovery::InconsistentObservation),
    };
    let read = match read {
        Some(Ok(read)) => read,
        Some(Err(_)) => {
            observation.content = recovery(ProjectionRecovery::ReadUnavailable);
            return observation;
        }
        None => return observation,
    };
    let matches = |record: &ProtectedRequestRecord| {
        record.validate().is_ok()
            && scope(
                &record.identity,
                query.project_id,
                query.conversation_id,
                request_id,
            )
            && expected.is_none_or(|identity| identity == &record.identity)
    };
    match read {
        ExactRequestRead::RecoveryRequired { reason } => {
            observation.content = recovery(ProjectionRecovery::Archive(reason));
        }
        ExactRequestRead::Redacted { request, tombstone } => {
            if matches(&request)
                && tombstone.validate().is_ok()
                && tombstone.identity == request.identity
            {
                observation.identity = Some(request.identity);
                observation.provenance = Some(request.provenance);
                observation.content = Observation::Available(RequestContent::Redacted);
            }
        }
        ExactRequestRead::Present {
            request,
            turn,
            body,
        } => {
            if !matches(&request) {
                return observation;
            }
            // Protected identity stays useful even if its deletable body or
            // native DTO is damaged. Its presence grants no provider acceptance.
            observation.identity = Some(request.identity.clone());
            observation.provenance = Some(request.provenance.clone());
            if matches!(request.provenance, RequestProvenance::RetainedInput { .. }) {
                observation.content = recovery(ProjectionRecovery::Archive(
                    RecoveryReason::RetainedInputNotAccepted,
                ));
            } else if turn.validate().is_err()
                || turn.identity != request.identity
                || turn.body.size != body.len() as u64
                || turn.body.hash != format!("{:x}", Sha256::digest(&body))
            {
                observation.content = recovery(ProjectionRecovery::InvalidContent);
            } else if !budget.take(body.len()) {
                observation.content = recovery(ProjectionRecovery::ResponseBudgetExceeded);
            } else {
                observation.content = match exact_turn_body(&body, &request.identity) {
                    Ok(body) => Observation::Available(RequestContent::Turn(Box::new(
                        body.decoded().clone(),
                    ))),
                    Err(_) => recovery(ProjectionRecovery::InvalidContent),
                };
            }
        }
    }
    observation
}
fn active(
    query: &OrdinaryHistoryRequest,
    read: ArchiveRecordRead<ArchiveActiveTurnView>,
    request: Option<codeswitch_orchestrator::Result<ExactRequestRead>>,
    budget: &mut Budget,
) -> Observation<ActiveObservation> {
    let view = match read {
        ArchiveRecordRead::Present(view) => view,
        ArchiveRecordRead::RecoveryRequired { reason } => {
            return recovery(ProjectionRecovery::Archive(reason))
        }
    };
    if view.record.validate().is_err()
        || view.record.project_id != query.project_id
        || view.record.conversation_id != query.conversation_id
        || view.epoch.is_nil()
        || view.revision == 0
        || view.lifecycle_revision > i64::MAX as u64
    {
        return recovery(ProjectionRecovery::InconsistentObservation);
    }
    let request = match &view.record.identity {
        Some(identity) => Some(exact(
            query,
            identity.request_id,
            Some(identity),
            request,
            budget,
        )),
        None if request.is_none() => None,
        None => return recovery(ProjectionRecovery::InconsistentObservation),
    };
    Observation::Available(ActiveObservation {
        identity: view.record.identity,
        request,
        epoch: view.epoch,
        lifecycle_revision: view.lifecycle_revision,
        revision: view.revision,
    })
}
fn history(
    query: &OrdinaryHistoryRequest,
    read: codeswitch_orchestrator::Result<ArchiveRecordRead<OrdinaryHistoryContent>>,
    active: &Observation<ActiveObservation>,
    budget: &mut Budget,
) -> Observation<HistoryWindow> {
    let content = match read {
        Ok(ArchiveRecordRead::Present(content)) => content,
        Ok(ArchiveRecordRead::RecoveryRequired { reason }) => {
            return recovery(ProjectionRecovery::Archive(reason))
        }
        Err(_) => return recovery(ProjectionRecovery::ReadUnavailable),
    };
    let header = &content.conversation;
    if header.record.project_id != query.project_id
        || header.record.conversation_id != query.conversation_id
        || header.epoch.is_nil()
        || header.revision == 0
        || matches!(active, Observation::Available(active) if active.epoch != header.epoch || active.lifecycle_revision != header.lifecycle_revision)
        || content.history.turns.len() > query.limit
        || content.history.through_ordinal > header.record.closed_through_ordinal
        || content
            .history
            .next_cursor
            .as_ref()
            .is_some_and(|cursor| cursor.is_empty() || cursor.len() > MAX_CURSOR)
    {
        return recovery(ProjectionRecovery::InconsistentObservation);
    }
    let size = content
        .latest
        .turn
        .iter()
        .map(|turn| turn.body.len())
        .chain(content.history.turns.iter().map(|turn| turn.body.len()))
        .try_fold(header.body.len(), usize::checked_add);
    if !size.is_some_and(|size| budget.take(size)) {
        return recovery(ProjectionRecovery::ResponseBudgetExceeded);
    }
    let decoded = (|| -> Result<HistoryWindow> {
        let decoded_header = decode_conversation(header)?;
        let latest = decode_latest_turn(&content.latest, header)?;
        let mut before = None;
        let (mut turns, mut requests) = (BTreeSet::new(), BTreeSet::new());
        let mut closed = Vec::with_capacity(content.history.turns.len());
        for view in &content.history.turns {
            checked(
                view.record.closed
                    && view.record.ordinal <= content.history.through_ordinal
                    && before.is_none_or(|previous| view.record.ordinal < previous)
                    && turns.insert(view.record.identity.turn_id)
                    && requests.insert(view.record.identity.request_id),
            )?;
            before = Some(view.record.ordinal);
            if let Some(latest) = &content.latest.turn {
                if view.record.ordinal == latest.record.ordinal
                    || view.record.identity.turn_id == latest.record.identity.turn_id
                {
                    checked(view.record == latest.record && view.body == latest.body)?;
                }
            }
            closed.push(decode_turn(view, header)?.decoded().clone());
        }
        Ok(HistoryWindow {
            header: decoded_header
                .decoded()
                .conversation_without_turns()
                .clone(),
            latest_turn: latest.map(|turn| turn.decoded().clone()),
            closed_turns: closed,
            through_ordinal: content.history.through_ordinal,
            next_cursor: content.history.next_cursor,
            epoch: header.epoch,
            lifecycle_revision: header.lifecycle_revision,
            conversation_revision: header.revision,
            redaction_generation: header.record.redaction_generation,
            page_size: query.limit,
        })
    })();
    match decoded {
        Ok(window) => Observation::Available(window),
        Err(_) => recovery(ProjectionRecovery::InvalidContent),
    }
}
/// Pure projection after orchestrator authorization and authenticated reads.
/// No store/runtime lookup, legacy fallback, provider field guess, or effect is
/// performed here. Scope failures reject the entire mismatched observation;
/// body/page failures remain local to their component.
pub(crate) fn project(
    query: &OrdinaryHistoryRequest,
    view: OrdinaryHistoryView,
) -> Result<NativeArchiveProjection> {
    checked(
        !query.project_id.is_nil()
            && !query.conversation_id.is_nil()
            && query.original_request_id.is_none_or(|id| !id.is_nil())
            && (1..=MAX_PAGE).contains(&query.limit)
            && view.project_id == query.project_id
            && view.conversation_id == query.conversation_id
            && query.original_request_id.is_some() == view.requested.is_some(),
    )?;
    // Prioritize independent operation evidence. If a page exceeds the remaining
    // 16 MiB source budget, preserve identities and reject that complete page.
    let mut budget = Budget(MAX_BODY_BYTES);
    let active = active(query, view.active, view.active_request, &mut budget);
    let requested = query
        .original_request_id
        .map(|request| exact(query, request, None, view.requested, &mut budget));
    let history = history(query, view.content, &active, &mut budget);
    Ok(NativeArchiveProjection {
        project_id: query.project_id,
        conversation_id: query.conversation_id,
        active,
        requested,
        history,
    })
}
