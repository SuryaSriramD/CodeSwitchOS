//! One original pending read reply; this is neither restored from history nor
//! an admission or execution capability. Only NativeSupervisor owns this value.
use crate::{
    native_transport::{ChunkWrite, TransportEvent},
    supervisor_read_tools::LiveSupervisorReads,
    supervisor_request::{check_stop, denied, persist},
    Result,
};
use codeswitch_providers::session::{
    OutboundFrame, OutboundOperation, SessionEvent, SupervisorReadCall, SupervisorReadEvent,
    SupervisorReadRequest, MAX_SUPERVISOR_READ_CALLS,
};
use codeswitch_storage::DispatchGuard;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::atomic::AtomicBool,
    time::Duration,
};

struct CallState {
    call: SupervisorReadCall,
    requested: bool,
    queued: bool,
    written: bool,
    completed: bool,
}
struct PendingRead {
    request: SupervisorReadRequest,
    frame: Option<OutboundFrame>,
    intent: Option<Value>,
    persisted: bool,
    queued: bool,
}
#[derive(Default)]
pub(super) struct ReadRouter {
    calls: BTreeMap<String, CallState>,
    pending: Option<PendingRead>,
    waiting: VecDeque<SupervisorReadRequest>,
}
impl ReadRouter {
    pub(super) fn handles(event: &TransportEvent) -> bool {
        matches!(
            event,
            TransportEvent::Session {
                event: SessionEvent::SupervisorRead(_),
                ..
            }
        ) || matches!(event,TransportEvent::FrameWritten(f) if f.operation==OutboundOperation::SupervisorReadReply)
    }
    pub(super) fn observe(&mut self, event: &TransportEvent) -> Result<()> {
        match event {
            TransportEvent::Session {
                event: SessionEvent::SupervisorRead(SupervisorReadEvent::Started(call)),
                ..
            } => {
                if self.calls.len() >= MAX_SUPERVISOR_READ_CALLS
                    || self.calls.contains_key(call.call_id())
                {
                    return Err(invalid());
                }
                self.calls.insert(
                    call.call_id().into(),
                    CallState {
                        call: call.clone(),
                        requested: false,
                        queued: false,
                        written: false,
                        completed: false,
                    },
                );
            }
            TransportEvent::Session {
                event: SessionEvent::SupervisorRead(SupervisorReadEvent::Requested(request)),
                ..
            } => {
                let call = request.call();
                let state = self.calls.get_mut(call.call_id()).ok_or_else(invalid)?;
                if state.call != *call || state.requested || state.completed {
                    return Err(invalid());
                }
                state.requested = true;
                if self.pending.is_none() {
                    self.pending = Some(PendingRead::new(request.clone()));
                } else {
                    // Each waiting request owns a distinct entry in the <=32
                    // call ledger. No reply frame or response is allocated yet.
                    if self.waiting.len() >= MAX_SUPERVISOR_READ_CALLS - 1 {
                        return Err(invalid());
                    }
                    self.waiting.push_back(request.clone());
                }
            }
            TransportEvent::Session {
                event: SessionEvent::SupervisorRead(SupervisorReadEvent::Completed(call)),
                ..
            } => {
                let state = self.calls.get_mut(call.call_id()).ok_or_else(invalid)?;
                if state.call != *call || !state.requested || state.completed || !state.queued {
                    return Err(invalid());
                }
                state.completed = true;
            }
            TransportEvent::Session {
                event: SessionEvent::SupervisorRead(SupervisorReadEvent::Resolved(request)),
                ..
            } => {
                let state = self
                    .calls
                    .get(request.call().call_id())
                    .ok_or_else(invalid)?;
                if state.call != *request.call() || !state.requested {
                    return Err(invalid());
                }
                // The typed protocol invalidates future writes. Late exact input
                // receipts remain observations; this event never implies them.
            }
            TransportEvent::FrameWritten(written)
                if written.operation == OutboundOperation::SupervisorReadReply =>
            {
                let p = self.pending.as_ref().ok_or_else(invalid)?;
                let frame = p.frame.as_ref().ok_or_else(invalid)?;
                if !p.persisted
                    || !p.queued
                    || written.binding.as_ref() != frame.binding()
                    || written.wire_digest != frame.digest()
                    || written.profile_digest.as_deref() != frame.profile_digest()
                    || written.input_digest.is_some()
                    || written.approval_reply.is_some()
                    || written.byte_count != frame.bytes().len()
                {
                    return Err(invalid());
                }
                let state = self
                    .calls
                    .get_mut(p.request.call().call_id())
                    .ok_or_else(invalid)?;
                if state.written {
                    return Err(invalid());
                }
                state.written = true;
            }
            _ => return Err(invalid()),
        }
        if self.pending.as_ref().is_some_and(|p| {
            self.calls
                .get(p.request.call().call_id())
                .is_some_and(|c| c.written)
        }) {
            self.pending = self.waiting.pop_front().map(PendingRead::new);
        }
        Ok(())
    }
    pub(super) fn request_to_prepare(&self) -> Option<&SupervisorReadRequest> {
        self.pending
            .as_ref()
            .filter(|p| p.frame.is_none())
            .map(|p| &p.request)
    }
    pub(super) fn prepared(&mut self, frame: OutboundFrame, response: &str) -> Result<()> {
        let p = self.pending.as_mut().ok_or_else(invalid)?;
        let m = frame.supervisor_read_reply().ok_or_else(invalid)?;
        if p.frame.is_some()
            || m.request().call() != p.request.call()
            || m.request().request_id() != p.request.request_id()
        {
            return Err(invalid());
        }
        let exact_response =
            json!({"contentItems":[{"type":"inputText","text":response}],"success":true});
        if format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&exact_response).map_err(persist)?)
        ) != m.response_digest()
        {
            return Err(invalid());
        }
        let read: Value = serde_json::from_str(response).map_err(persist)?;
        let observation = read.pointer("/result/observation").ok_or_else(invalid)?;
        // Only bounded provenance is repeated in the durable journal. Exact
        // redacted response bytes are held once by the original reply frame.
        p.intent = Some(
            json!({"callId":p.request.call().call_id(),"rpcId":p.request.request_id(),"tool":p.request.call().tool(),"argumentDigest":p.request.call().argument_digest(),"profileDigest":frame.profile_digest(),"wireDigest":frame.digest(),"wireBytes":frame.bytes().len(),"responseDigest":format!("{:x}",Sha256::digest(response.as_bytes())),"readObservation":observation,"handle":read.pointer("/result/handle"),"source":read.pointer("/result/source"),"inputWritten":false,"providerAccepted":false}),
        );
        p.frame = Some(frame);
        Ok(())
    }
    pub(super) fn intent(&self) -> Option<Value> {
        self.pending
            .as_ref()
            .filter(|p| !p.persisted)
            .and_then(|p| p.intent.clone())
    }
    pub(super) fn mark_persisted(&mut self) -> Result<()> {
        let p = self.pending.as_mut().ok_or_else(invalid)?;
        if p.intent.is_none() || p.persisted {
            return Err(invalid());
        }
        p.persisted = true;
        Ok(())
    }
    pub(super) fn frame_to_queue(&self) -> Option<&OutboundFrame> {
        self.pending
            .as_ref()
            .filter(|p| p.persisted && !p.queued)
            .and_then(|p| p.frame.as_ref())
    }
    pub(super) fn mark_queued(&mut self) -> Result<()> {
        let p = self.pending.as_mut().ok_or_else(invalid)?;
        if !p.persisted || p.queued || p.frame.is_none() {
            return Err(invalid());
        }
        p.queued = true;
        self.calls
            .get_mut(p.request.call().call_id())
            .ok_or_else(invalid)?
            .queued = true;
        Ok(())
    }
    pub(super) fn validate_chunk(&self, chunk: &ChunkWrite<'_>) -> bool {
        let Some(p) = self.pending.as_ref() else {
            return false;
        };
        let Some(frame) = p.frame.as_ref() else {
            return false;
        };
        let Some(meta) = chunk.supervisor_read_reply() else {
            return false;
        };
        p.persisted
            && p.queued
            && chunk.operation() == OutboundOperation::SupervisorReadReply
            && chunk.frame_bytes() == frame.bytes()
            && chunk.binding() == frame.binding()
            && chunk.wire_digest() == frame.digest()
            && chunk.profile_digest() == frame.profile_digest()
            && meta.request().call() == p.request.call()
            && meta.request().request_id() == p.request.request_id()
    }
    pub(super) fn settled(&self) -> bool {
        self.pending.is_none()
            && self.waiting.is_empty()
            && self
                .calls
                .values()
                .all(|c| c.requested && c.written && c.completed)
    }
    /// The real caller supplies its fresh claimed authority gate. Waiting for
    /// an exact late receipt still requires the original owner and deadline;
    /// this path never queues input or renews a budget.
    pub(super) fn observe_only_wait(
        &self,
        reads: &LiveSupervisorReads<'_, '_>,
        stop: &AtomicBool,
        guard: DispatchGuard<'_>,
        remaining: impl FnOnce() -> Duration,
    ) -> Result<()> {
        check_stop(stop)?;
        if self.settled() {
            return Err(invalid());
        }
        reads.revalidate_for_delivery(&guard)?;
        if remaining().is_zero() {
            return Err(denied("Supervisor turn deadline expired"));
        }
        Ok(())
    }
}
impl PendingRead {
    fn new(request: SupervisorReadRequest) -> Self {
        Self {
            request,
            frame: None,
            intent: None,
            persisted: false,
            queued: false,
        }
    }
}
fn invalid() -> crate::Error {
    denied("Supervisor read protocol is unresolved")
}
#[cfg(test)]
#[path = "native_supervisor_reads_tests.rs"]
mod tests;
