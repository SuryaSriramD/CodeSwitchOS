//! Actual archived callback reducer. Pure body/evidence preparation is separate
//! from the exact native-handle observation seal held by the pending Send child.
//! No provider write, answer, process launch or ownership settlement lives here.
use super::*;
use codeswitch_orchestrator::{
    chat_evidence::{AppendChatEvidence, ChatEvidenceIdentity},
    ordinary_history::OrdinarySendBookkeeping,
};
pub(super) struct PreparedEffect {
    pub(super) evidence: Option<AppendChatEvidence>,
    pub(super) bookkeeping: OrdinarySendBookkeeping,
}
fn activity(kind: ActivityKind, text: &str, paths: Vec<String>) -> OrdinarySendBookkeeping {
    OrdinarySendBookkeeping::Activity(ActivityUpdate {
        kind,
        text: safe(text.as_bytes(), 3500),
        affected_paths: paths,
        evidence_refs: vec![],
    })
}
pub(super) fn prepare(
    header: &mut Conversation,
    turn: &mut Turn,
    inherited: Option<&ChatEvidenceIdentity>,
    run: Uuid,
    manifest: Uuid,
    effect: Effect,
) -> Result<PreparedEffect> {
    prepare_inner(header, turn, inherited, run, Some(manifest), effect)
}
/// Closed observation-only reducer used by the retained batch producer. There
/// is no context-delivery identity and no request/reply action in this route.
pub(super) fn prepare_output(
    header: &mut Conversation,
    turn: &mut Turn,
    inherited: Option<&ChatEvidenceIdentity>,
    run: Uuid,
    effect: Effect,
) -> Result<PreparedEffect> {
    checked(matches!(
        &effect,
        Effect::ProtocolObservation { .. }
            | Effect::StreamMessage { complete: true, .. }
            | Effect::CommandCompleted { .. }
            | Effect::FilesChanged { .. }
            | Effect::Event(DemoEventKind::Message, _)
    ))?;
    prepare_inner(header, turn, inherited, run, None, effect)
}
fn prepare_inner(
    header: &mut Conversation,
    turn: &mut Turn,
    inherited: Option<&ChatEvidenceIdentity>,
    run: Uuid,
    manifest: Option<Uuid>,
    effect: Effect,
) -> Result<PreparedEffect> {
    let evidence =
        crate::direct_chat::evidence::effect_request(header, turn, inherited, run, &effect)?;
    let bookkeeping = match effect {
        Effect::ProtocolObservation { .. } => OrdinarySendBookkeeping::None,
        Effect::Delivered(acknowledged) => {
            if let Some(skill) = &mut turn.skill_delivery {
                skill.state = if acknowledged {
                    "acknowledged"
                } else {
                    "delivered"
                }
                .into();
            }
            OrdinarySendBookkeeping::Delivery {
                manifest: manifest.ok_or(INVALID)?,
                acknowledged,
            }
        }
        Effect::ContextDelivery {
            manifest_id,
            acknowledged,
        } => OrdinarySendBookkeeping::Delivery {
            manifest: manifest_id,
            acknowledged,
        },
        Effect::Settings { model, effort } => {
            if model.is_some() {
                turn.effective_model = model;
            }
            if effort.is_some() {
                turn.effective_effort = effort;
            }
            OrdinarySendBookkeeping::None
        }
        Effect::Session(session) => {
            checked(header.provider == session.provider)?;
            header.native_session = Some(session);
            OrdinarySendBookkeeping::None
        }
        Effect::Event(kind, text) => {
            event(turn, kind.clone(), &text);
            let kind = match kind {
                DemoEventKind::File => ActivityKind::FilesChanged,
                DemoEventKind::Error => ActivityKind::Blocker,
                DemoEventKind::Message => ActivityKind::Intention,
                _ => ActivityKind::Progress,
            };
            activity(kind, &text, vec![])
        }
        Effect::CommandCompleted {
            command,
            output,
            exit_code,
        } => {
            let observed = exit_code.filter(|code| *code >= 0);
            let status = match exit_code {
                Some(code) if code >= 0 => format!("Provider reported command exit: {code}"),
                Some(code) => format!(
                    "Provider reported command status: {code}; command exit is unconfirmed."
                ),
                None => "Command exit is unconfirmed; the provider supplied no exit code.".into(),
            };
            let text = format!("{status}\n{command}\n{output}");
            event(turn, DemoEventKind::Command, &text);
            activity(
                if observed.is_some() && is_check_command(&command) {
                    ActivityKind::CheckResult
                } else {
                    ActivityKind::Progress
                },
                &text,
                vec![],
            )
        }
        Effect::StreamMessage { id, text, complete } => {
            if let Some(existing) = turn.message_events.get(&id).and_then(|sequence| {
                turn.events
                    .iter_mut()
                    .find(|event| event.sequence == *sequence)
            }) {
                existing.text = safe(text.as_bytes(), MAX_EVENT_TEXT);
            } else {
                event(turn, DemoEventKind::Message, &text);
                turn.message_events
                    .insert(id, turn.events.last().ok_or(INVALID)?.sequence);
            }
            if complete {
                activity(ActivityKind::Intention, &text, vec![])
            } else {
                OrdinarySendBookkeeping::None
            }
        }
        Effect::FilesChanged { text, paths } => {
            event(turn, DemoEventKind::File, &text);
            activity(ActivityKind::FilesChanged, &text, paths)
        }
        Effect::Usage(usage) => {
            turn.usage = Some(usage);
            OrdinarySendBookkeeping::None
        }
        Effect::Request(request) => {
            turn.requests.push(request);
            OrdinarySendBookkeeping::None
        }
        Effect::RequestWritten(id) => {
            if let Some(request) = turn
                .requests
                .iter_mut()
                .find(|request| request.id == id && request.state == RequestState::Writing)
            {
                request.state = RequestState::Written;
            }
            OrdinarySendBookkeeping::None
        }
        Effect::Resolved(id) => {
            if let Some(request) = turn.requests.iter_mut().find(|request| request.id == id) {
                request.state = RequestState::Resolved;
            }
            OrdinarySendBookkeeping::None
        }
    };
    Ok(PreparedEffect {
        evidence,
        bookkeeping,
    })
}
impl ChatService {
    pub(in crate::direct_chat) fn record_archive_effect(
        &self,
        conversation: &str,
        turn: &str,
        run: &ProjectRunHandle,
        manifest: Uuid,
        effect: Effect,
    ) -> Result<()> {
        let inherited = self
            .inner
            .lock()
            .map_err(|_| "Original evidence identity is unavailable")?
            .evidence_identities
            .get(turn)
            .cloned();
        let mut runtime = self
            .archive_runtime
            .lock()
            .map_err(|_| "Archived working data is unavailable")?;
        let mut pending = self
            .pending_publications
            .lock()
            .map_err(|_| "Original pending saves are unavailable")?;
        runtime
            .as_mut()
            .ok_or("No original live archived callback owner is attached.")?
            .effect(
                self,
                &mut pending,
                conversation,
                turn,
                inherited.as_ref(),
                run,
                manifest,
                effect,
            )
    }
}
#[cfg(test)]
#[path = "direct_chat_archive_effects_tests.rs"]
mod tests;
