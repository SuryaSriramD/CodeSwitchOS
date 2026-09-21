//! Scoped reads on the original worker connection. These typed requests remain
//! distinct from supervisor authority and never create another model turn.
use super::*;

#[derive(Debug)]
pub(super) struct WorkerReadCallState {
    call: WorkerReadCall,
    request_key: Option<String>,
    completed: bool,
}

fn canonical_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

impl CodexSession {
    fn worker_read_call(
        &self,
        p: &Value,
        item: &Value,
        call_id: &str,
    ) -> Result<WorkerReadCall, SessionError> {
        self.match_thread(p)?;
        let turn = id(p, "turnId")?;
        self.require_active_turn(&turn)?;
        let active = self.active.as_ref().ok_or(SessionError::InvalidState)?;
        if active.interrupt_requested
            || !self.profile.has_worker_context_reads_v1()
            || !item["namespace"].is_null()
        {
            return Err(SessionError::BindingMismatch);
        }
        let tool = WorkerReadTool::from_wire(&id(item, "tool")?)?;
        let args = item.get("arguments").ok_or(SessionError::InvalidInput)?;
        let encoded = serde_json::to_vec(args).map_err(|_| SessionError::InvalidInput)?;
        if encoded.len() > MAX_WORKER_READ_ARGUMENTS {
            return Err(SessionError::LimitExceeded);
        }
        let fields = args.as_object().ok_or(SessionError::InvalidInput)?;
        match tool {
            WorkerReadTool::TeamSnapshot
                if fields.keys().any(|key| key != "cursor")
                    || fields.get("cursor").is_some_and(|value| {
                        value.as_str().is_none_or(|value| !canonical_uuid(value))
                    }) =>
            {
                return Err(SessionError::InvalidInput)
            }
            WorkerReadTool::EvidenceRead
                if fields.len() != 3
                    || args["snapshotId"]
                        .as_str()
                        .is_none_or(|s| !canonical_uuid(s))
                    || args["sequence"].as_u64().is_none_or(|v| v == 0)
                    || args["updateId"].as_str().is_none_or(|s| !digest_valid(s)) =>
            {
                return Err(SessionError::InvalidInput)
            }
            _ => {}
        }
        Ok(WorkerReadCall {
            binding: active.intent.binding.clone(),
            session_id: self
                .native_session
                .clone()
                .ok_or(SessionError::InvalidState)?,
            turn_id: turn,
            call_id: call_id.into(),
            tool,
            arguments: args.clone(),
            argument_digest: hash(&encoded),
        })
    }
    pub(super) fn worker_read_lifecycle(
        &mut self,
        method: &str,
        p: &Value,
    ) -> Result<Vec<SessionEvent>, SessionError> {
        let item = &p["item"];
        let call_id = id(item, "id")?;
        let call = self.worker_read_call(p, item, &call_id)?;
        if item
            .as_object()
            .ok_or(SessionError::InvalidInput)?
            .keys()
            .any(|k| {
                !matches!(
                    k.as_str(),
                    "type"
                        | "id"
                        | "namespace"
                        | "tool"
                        | "arguments"
                        | "status"
                        | "contentItems"
                        | "success"
                        | "durationMs"
                )
            })
        {
            return Err(SessionError::InvalidInput);
        }
        if method == "item/started" {
            if self.worker_read_calls.len() >= MAX_WORKER_READ_CALLS
                || self.worker_read_calls.contains_key(&call_id)
            {
                return Err(SessionError::LimitExceeded);
            }
            if item["status"] != "inProgress"
                || !item["contentItems"].is_null()
                || !item["success"].is_null()
            {
                return Err(SessionError::InvalidInput);
            }
            let active = self.active.as_mut().expect("checked");
            if active.items.len() >= 256
                || active.items.insert(call_id.clone(), Value::Null).is_some()
            {
                return Err(SessionError::RequestIdentity);
            }
            self.worker_read_calls.insert(
                call_id,
                WorkerReadCallState {
                    call: call.clone(),
                    request_key: None,
                    completed: false,
                },
            );
            return Ok(vec![SessionEvent::WorkerRead(WorkerReadEvent::Started(
                call,
            ))]);
        }
        let saved = self
            .worker_read_calls
            .get(&call_id)
            .ok_or(SessionError::RequestIdentity)?;
        if saved.call != call
            || saved.completed
            || item["status"] != "completed"
            || item["success"] != true
        {
            return Err(SessionError::BindingMismatch);
        }
        let key = saved
            .request_key
            .as_ref()
            .ok_or(SessionError::RequestIdentity)?;
        let reply = self
            .worker_read_replies
            .get(key)
            .ok_or(SessionError::RequestIdentity)?;
        let response = serde_json::json!({"contentItems":item["contentItems"],"success":true});
        if reply.stage == ReplyStage::Prepared
            || hash(&serde_json::to_vec(&response).map_err(|_| SessionError::InvalidInput)?)
                != reply.response_digest
        {
            return Err(SessionError::BindingMismatch);
        }
        self.worker_read_calls
            .get_mut(&call_id)
            .expect("checked")
            .completed = true;
        if !self
            .active
            .as_mut()
            .expect("checked")
            .closed_items
            .insert(call_id)
        {
            return Err(SessionError::RequestIdentity);
        }
        Ok(vec![SessionEvent::WorkerRead(WorkerReadEvent::Completed(
            call,
        ))])
    }
    pub(super) fn worker_read_request(
        &mut self,
        value: &Value,
        request_id: RequestId,
    ) -> Result<Vec<SessionEvent>, SessionError> {
        let p = &value["params"];
        if p.as_object()
            .ok_or(SessionError::InvalidInput)?
            .keys()
            .any(|k| {
                !matches!(
                    k.as_str(),
                    "threadId" | "turnId" | "callId" | "namespace" | "tool" | "arguments"
                )
            })
        {
            return Err(SessionError::InvalidInput);
        }
        let call_id = id(p, "callId")?;
        let call = self.worker_read_call(p, p, &call_id)?;
        let saved = self
            .worker_read_calls
            .get_mut(&call_id)
            .ok_or(SessionError::RequestIdentity)?;
        if saved.call != call || saved.completed || saved.request_key.is_some() {
            return Err(SessionError::BindingMismatch);
        }
        let key = request_key(&request_id);
        saved.request_key = Some(key.clone());
        let request = WorkerReadRequest {
            owner: Arc::clone(&self.reply_owner),
            request_id,
            call,
        };
        self.server_bindings
            .insert(key.clone(), request.call.binding.clone());
        self.worker_read_requests.insert(key, request.clone());
        Ok(vec![SessionEvent::WorkerRead(WorkerReadEvent::Requested(
            request,
        ))])
    }
    fn validate_worker_read_request(&self, r: &WorkerReadRequest) -> Result<(), SessionError> {
        self.healthy()?;
        let key = request_key(&r.request_id);
        let active = self.active.as_ref().ok_or(SessionError::InvalidState)?;
        let saved = self
            .worker_read_requests
            .get(&key)
            .ok_or(SessionError::RequestIdentity)?;
        if !Arc::ptr_eq(&r.owner, &self.reply_owner)
            || saved.call != r.call
            || saved.request_id != r.request_id
            || self.resolved_requests.contains(&key)
            || active.completed
            || active.interrupt_requested
            || active.intent.binding != r.call.binding
            || active.native_id.as_deref() != Some(r.call.turn_id.as_str())
            || self.native_session.as_deref() != Some(r.call.session_id.as_str())
            || self
                .worker_read_calls
                .get(&r.call.call_id)
                .is_none_or(|c| c.completed || c.call != r.call)
        {
            return Err(SessionError::BindingMismatch);
        }
        Ok(())
    }
    pub fn prepare_worker_read_reply(
        &mut self,
        r: &WorkerReadRequest,
        text: &str,
    ) -> Result<OutboundFrame, SessionError> {
        self.validate_worker_read_request(r)?;
        let key = request_key(&r.request_id);
        if self.worker_read_replies.contains_key(&key)
            || text.is_empty()
            || text.len() > MAX_WORKER_READ_RESULT
        {
            return Err(SessionError::LimitExceeded);
        }
        // The scoped reader returns a bounded JSON object; reject malformed or
        // ambiguous result bytes before sealing the one original reply.
        if !parse_read_profile(text.as_bytes())?.is_object() {
            return Err(SessionError::InvalidInput);
        }
        let response =
            serde_json::json!({"contentItems":[{"type":"inputText","text":text}],"success":true});
        let response_digest =
            hash(&serde_json::to_vec(&response).map_err(|_| SessionError::InvalidInput)?);
        let mut frame = OutboundFrame::new(
            OutboundOperation::WorkerReadReply,
            Some(r.call.binding.clone()),
            serde_json::json!({"id":r.request_id,"result":response}),
        )?;
        let total = self
            .worker_read_total
            .checked_add(frame.bytes().len())
            .ok_or(SessionError::LimitExceeded)?;
        if frame.bytes().len() > MAX_WORKER_READ_WIRE || total > MAX_WORKER_READ_TOTAL {
            return Err(SessionError::LimitExceeded);
        }
        frame.profile_digest = Some(self.profile.digest());
        frame.profile = Some(self.profile.clone());
        frame.worker_read_reply = Some(WorkerReadReplyMetadata {
            owner: Arc::clone(&self.reply_owner),
            request: r.clone(),
            profile_digest: self.profile.digest(),
            response_digest: response_digest.clone(),
        });
        self.worker_read_replies.insert(
            key,
            PreparedReadReply {
                wire_digest: frame.digest(),
                response_digest,
                stage: ReplyStage::Prepared,
            },
        );
        self.worker_read_total = total;
        Ok(frame)
    }
    fn worker_read_reply_record(
        &self,
        frame: &OutboundFrame,
    ) -> Result<&PreparedReadReply, SessionError> {
        let m = frame
            .worker_read_reply()
            .ok_or(SessionError::InvalidInput)?;
        let saved = self
            .worker_read_replies
            .get(&request_key(&m.request.request_id))
            .ok_or(SessionError::RequestIdentity)?;
        if !Arc::ptr_eq(&m.owner, &self.reply_owner)
            || frame.operation() != OutboundOperation::WorkerReadReply
            || frame.binding() != Some(&m.request.call.binding)
            || m.profile_digest != self.profile.digest()
            || frame.profile_digest() != Some(m.profile_digest.as_str())
            || frame.profile() != Some(&self.profile)
            || saved.wire_digest != frame.digest()
            || saved.response_digest != m.response_digest
        {
            return Err(SessionError::BindingMismatch);
        }
        Ok(saved)
    }
    pub fn claim_worker_read_reply(
        &mut self,
        frame: &OutboundFrame,
    ) -> Result<WorkerReadReplyClaim, SessionError> {
        let m = frame
            .worker_read_reply()
            .ok_or(SessionError::InvalidInput)?;
        self.validate_worker_read_request(&m.request)?;
        if self.worker_read_reply_record(frame)?.stage != ReplyStage::Prepared {
            return Err(SessionError::RequestIdentity);
        }
        let key = request_key(&m.request.request_id);
        self.worker_read_replies
            .get_mut(&key)
            .expect("checked")
            .stage = ReplyStage::Claimed;
        Ok(WorkerReadReplyClaim {
            owner: Arc::clone(&self.reply_owner),
            request_key: key,
            wire_digest: frame.digest(),
            frame: Arc::new(frame.retain_for_approval_claim()),
        })
    }
    fn validate_worker_read_claim(&self, c: &WorkerReadReplyClaim) -> Result<(), SessionError> {
        let saved = self.worker_read_reply_record(c.frame())?;
        let m = c
            .frame()
            .worker_read_reply()
            .ok_or(SessionError::InvalidInput)?;
        if !Arc::ptr_eq(&c.owner, &self.reply_owner)
            || c.request_key != request_key(&m.request.request_id)
            || c.wire_digest != saved.wire_digest
            || saved.stage != ReplyStage::Claimed
        {
            return Err(SessionError::BindingMismatch);
        }
        Ok(())
    }
    pub fn validate_worker_read_reply_write(
        &self,
        c: &WorkerReadReplyClaim,
    ) -> Result<(), SessionError> {
        self.validate_worker_read_claim(c)?;
        self.validate_worker_read_request(&c.frame().worker_read_reply().expect("checked").request)
    }
    /// Exact late input receipts remain history after resolution/Stop; never revive a request.
    pub fn record_worker_read_reply_written(
        &mut self,
        c: WorkerReadReplyClaim,
    ) -> Result<(), SessionError> {
        self.validate_worker_read_claim(&c)?;
        self.worker_read_replies
            .get_mut(&c.request_key)
            .expect("checked")
            .stage = ReplyStage::Written;
        Ok(())
    }
    /// Inspect the same original request without consuming its one reply claim.
    pub fn validate_worker_read_request_current(
        &self,
        request: &WorkerReadRequest,
    ) -> Result<(), SessionError> {
        self.validate_worker_read_request(request)
    }
    /// Preparation does not renew the request or authorize transport writes.
    pub fn validate_worker_read_reply_current(
        &self,
        frame: &OutboundFrame,
    ) -> Result<(), SessionError> {
        self.worker_read_reply_record(frame)?;
        self.validate_worker_read_request(
            &frame
                .worker_read_reply()
                .ok_or(SessionError::InvalidInput)?
                .request,
        )
    }
}
