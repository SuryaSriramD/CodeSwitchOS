//! Reduction of one restricted original's untrusted typed output. Never grants
//! evaluation, promotion, account capacity release or process settlement.
use super::*;
use crate::native_transport::TransportEvent;
use codeswitch_providers::{
    protocol::{EventBody, TurnStatus},
    session::{OutboundFrame, OutboundOperation, ReviewerResponse, SessionEvent, TurnBinding},
};
pub(super) struct ReviewerOutput {
    binding: TurnBinding,
    wire: String,
    input: String,
    session: String,
    written: bool,
    accepted: Option<String>,
    text: Option<String>,
    item: Option<String>,
    completed: bool,
    failed: bool,
    bytes: usize,
}
impl ReviewerOutput {
    pub(super) fn new(frame: &OutboundFrame, session: &str) -> Result<Self> {
        if frame.operation() != OutboundOperation::StartTurn
            || session.is_empty()
            || session.len() > 256
        {
            return Err(unavailable());
        }
        Ok(Self {
            binding: frame.binding().cloned().ok_or_else(unavailable)?,
            wire: frame.digest(),
            input: frame.input_digest().ok_or_else(unavailable)?.into(),
            session: session.into(),
            written: false,
            accepted: None,
            text: None,
            item: None,
            completed: false,
            failed: false,
            bytes: 0,
        })
    }
    pub(super) fn observe(&mut self, event: &TransportEvent) -> Result<()> {
        if self.failed {
            return Err(unavailable());
        }
        let result = self.observe_inner(event);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn observe_inner(&mut self, event: &TransportEvent) -> Result<()> {
        match event {
            TransportEvent::Started { .. } | TransportEvent::Stderr { .. } => Ok(()),
            TransportEvent::FrameWritten(frame)
                if !self.written
                    && !self.completed
                    && frame.operation == OutboundOperation::StartTurn
                    && frame.binding.as_ref() == Some(&self.binding)
                    && frame.wire_digest == self.wire
                    && frame.input_digest.as_ref() == Some(&self.input)
                    && frame.approval_reply.is_none()
                    && frame.input_reply.is_none()
                    && frame.worker_read_reply.is_none() =>
            {
                self.written = true;
                Ok(())
            }
            TransportEvent::Session {
                event:
                    SessionEvent::ProviderAccepted {
                        binding,
                        native_turn_id,
                        input_digest,
                    },
                ..
            } if self.written
                && !self.completed
                && self.accepted.is_none()
                && binding == &self.binding
                && input_digest == &self.input
                && !native_turn_id.is_empty()
                && native_turn_id.len() <= 256 =>
            {
                self.accepted = Some(native_turn_id.clone());
                Ok(())
            }
            TransportEvent::Session {
                event:
                    SessionEvent::InputEchoed {
                        binding,
                        input_digest,
                    },
                ..
            } if self.written
                && !self.completed
                && binding == &self.binding
                && input_digest == &self.input =>
            {
                Ok(())
            }
            TransportEvent::Session {
                event: SessionEvent::Observed { binding, event },
                ..
            } if self.written
                && !self.completed
                && binding == &self.binding
                && self.accepted.is_some()
                && event.native_session_id.as_deref() == Some(self.session.as_str())
                && event.native_turn_id.as_ref() == self.accepted.as_ref() =>
            {
                match &event.body {
                    EventBody::TurnStarted => Ok(()),
                    EventBody::MessageStarted
                        if self.item.is_none()
                            && event
                                .native_item_id
                                .as_ref()
                                .is_some_and(|id| !id.is_empty() && id.len() <= 256) =>
                    {
                        self.item = event.native_item_id.clone();
                        Ok(())
                    }
                    EventBody::TextDelta { text }
                        if self.item.is_some() && event.native_item_id == self.item =>
                    {
                        self.bytes = self
                            .bytes
                            .checked_add(text.len())
                            .filter(|v| *v <= 24 * 1024)
                            .ok_or_else(unavailable)?;
                        Ok(())
                    }
                    EventBody::MessageCompleted { text }
                        if self.text.is_none()
                            && self.item.is_some()
                            && event.native_item_id == self.item
                            && !text.is_empty()
                            && text.len() <= 24 * 1024 =>
                    {
                        self.text = Some(text.clone());
                        Ok(())
                    }
                    EventBody::TurnCompleted {
                        status: TurnStatus::Completed,
                        ..
                    } if self.text.is_some() => {
                        self.completed = true;
                        Ok(())
                    }
                    _ => Err(unavailable()),
                }
            }
            _ => Err(unavailable()),
        }
    }
    pub(super) fn complete(&self) -> Result<Option<ReviewerResponse>> {
        if self.failed {
            return Err(unavailable());
        }
        if !self.completed {
            return Ok(None);
        }
        let text = self.text.as_deref().ok_or_else(unavailable)?;
        codeswitch_storage::screen_bytes(text.as_bytes()).map_err(fail)?;
        Ok(Some(
            ReviewerResponse::parse(text.as_bytes()).map_err(fail)?,
        ))
    }
}

#[cfg(test)]
#[path = "learning_review_native_result_tests.rs"]
mod tests;
