//! Typed responses on the same original Codex protocol owner.
use super::*;

#[derive(Debug)]
pub(super) struct PreparedInputReply {
    wire_digest: String,
    answer_digest: String,
    stage: ReplyStage,
}

impl CodexSession {
    fn validate_original_input(&self, request: &SessionInputRequest) -> Result<(), SessionError> {
        self.healthy()?;
        if !self.profile.has_codex_worker_input_answers_v1()
            || self.profile.has_supervisor_reads_v1()
            || !input_answers::supported_questions(request)
        {
            return Err(SessionError::UnsupportedProfile);
        }
        let active = self.active.as_ref().ok_or(SessionError::InvalidState)?;
        let key = request_key(request.request_id());
        if self.answer_requests.get(&key) != Some(request)
            || self.resolved_requests.contains(&key)
            || active.completed
            || active.interrupt_requested
            || &active.intent.binding != request.binding()
            || self.native_session.as_deref() != Some(request.native_session_id())
            || active.native_id.as_deref() != Some(request.native_turn_id())
            || active.closed_items.contains(request.item_id())
        {
            return Err(SessionError::InvalidState);
        }
        Ok(())
    }
    pub fn inspect_input_request(
        &self,
        request: &SessionInputRequest,
    ) -> Result<ValidatedInputRequest, SessionError> {
        self.validate_original_input(request)?;
        Ok(ValidatedInputRequest {
            owner: self.reply_owner.clone(),
            request: request.clone(),
            profile: self.profile.clone(),
        })
    }
    pub fn validate_input_request_current(
        &self,
        inspected: &ValidatedInputRequest,
    ) -> Result<(), SessionError> {
        if !Arc::ptr_eq(&self.reply_owner, &inspected.owner) || self.profile != inspected.profile {
            return Err(SessionError::InvalidState);
        }
        self.validate_original_input(&inspected.request)
    }
    pub fn prepare_input_reply(
        &mut self,
        request: &SessionInputRequest,
        answers: &InputAnswers,
    ) -> Result<OutboundFrame, SessionError> {
        self.validate_original_input(request)?;
        let answer_digest = input_answers_digest(request, answers)?;
        let key = request_key(request.request_id());
        if self.input_replies.contains_key(&key) {
            return Err(SessionError::InvalidState);
        }
        let wire_answers: BTreeMap<_, _> = answers
            .iter()
            .map(|(id, answers)| (id, json!({"answers":answers})))
            .collect();
        let mut frame = OutboundFrame::new(
            OutboundOperation::InputReply,
            Some(request.binding().clone()),
            json!({"id":request.request_id(),"result":{"answers":wire_answers}}),
        )?;
        frame.input_reply = Some(InputReplyMetadata {
            owner: self.reply_owner.clone(),
            request: request.clone(),
            answers: answers.clone(),
            answer_digest: answer_digest.clone(),
            profile: self.profile.clone(),
            profile_digest: self.profile.digest(),
        });
        self.input_replies.insert(
            key,
            PreparedInputReply {
                wire_digest: frame.digest(),
                answer_digest,
                stage: ReplyStage::Prepared,
            },
        );
        Ok(frame)
    }
    fn input_reply_record(
        &self,
        frame: &OutboundFrame,
    ) -> Result<&PreparedInputReply, SessionError> {
        let metadata = frame.input_reply().ok_or(SessionError::InvalidState)?;
        let record = self
            .input_replies
            .get(&request_key(metadata.request.request_id()))
            .ok_or(SessionError::InvalidState)?;
        if frame.operation() != OutboundOperation::InputReply
            || !Arc::ptr_eq(&self.reply_owner, &metadata.owner)
            || frame.binding() != Some(metadata.request.binding())
            || metadata.profile != self.profile
            || metadata.profile_digest != self.profile.digest()
            || record.wire_digest != frame.digest()
            || record.answer_digest != metadata.answer_digest
        {
            return Err(SessionError::InvalidState);
        }
        Ok(record)
    }
    pub fn validate_input_reply_current(&self, frame: &OutboundFrame) -> Result<(), SessionError> {
        if self.input_reply_record(frame)?.stage == ReplyStage::Written {
            return Err(SessionError::InvalidState);
        }
        self.validate_original_input(frame.input_reply().expect("checked").request())
    }
    pub fn claim_input_reply(
        &mut self,
        frame: &OutboundFrame,
    ) -> Result<InputReplyClaim, SessionError> {
        self.validate_input_reply_current(frame)?;
        if self.input_reply_record(frame)?.stage != ReplyStage::Prepared {
            return Err(SessionError::InvalidState);
        }
        let key = request_key(frame.input_reply().expect("checked").request().request_id());
        self.input_replies.get_mut(&key).expect("checked").stage = ReplyStage::Claimed;
        Ok(InputReplyClaim {
            owner: self.reply_owner.clone(),
            request_key: key,
            wire_digest: frame.digest(),
            frame: Arc::new(frame.retain_for_approval_claim()),
        })
    }
    fn validate_input_claim(&self, claim: &InputReplyClaim) -> Result<(), SessionError> {
        let record = self.input_reply_record(claim.frame())?;
        if !Arc::ptr_eq(&claim.owner, &self.reply_owner)
            || claim.request_key
                != request_key(
                    claim
                        .frame()
                        .input_reply()
                        .expect("checked")
                        .request()
                        .request_id(),
                )
            || claim.wire_digest != record.wire_digest
            || record.stage != ReplyStage::Claimed
        {
            return Err(SessionError::InvalidState);
        }
        Ok(())
    }
    pub fn validate_input_reply_write(&self, claim: &InputReplyClaim) -> Result<(), SessionError> {
        self.validate_input_claim(claim)?;
        self.validate_input_reply_current(claim.frame())
    }
    /// Exact complete input receipt, including a late receipt after native
    /// resolution/Stop. This never proves native acceptance or request validity.
    pub fn record_input_reply_written(
        &mut self,
        claim: InputReplyClaim,
    ) -> Result<(), SessionError> {
        self.validate_input_claim(&claim)?;
        self.input_replies
            .get_mut(&claim.request_key)
            .expect("checked")
            .stage = ReplyStage::Written;
        Ok(())
    }
}
