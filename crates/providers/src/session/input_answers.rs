//! Fixed typed User input responses. None of these objects grants core authority.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub type InputAnswers = BTreeMap<String, Vec<String>>;

pub(super) fn supported_questions(request: &SessionInputRequest) -> bool {
    request.questions().iter().all(|question| {
        if question.is_secret {
            return false;
        }
        let mut labels = BTreeSet::new();
        question
            .options
            .as_ref()
            .is_none_or(|options| options.iter().all(|option| labels.insert(&option.label)))
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct WorkerInputAnswersProfile {
    version: u8,
    max_requests: usize,
    max_questions: usize,
    max_answers_per_question: usize,
    max_answer_bytes: usize,
    max_encoded_answers_bytes: usize,
    secret_answers: bool,
    fresh_session_only: bool,
}
impl WorkerInputAnswersProfile {
    pub(super) fn fixed() -> Self {
        Self {
            version: 1,
            max_requests: 8,
            max_questions: 3,
            max_answers_per_question: 8,
            max_answer_bytes: 2048,
            max_encoded_answers_bytes: 8192,
            secret_answers: false,
            fresh_session_only: true,
        }
    }
}

/// Validate complete answers against the exact original observed questions.
/// The caller still screens sensitive text and authenticates explicit User intent.
pub fn validate_input_answers(
    request: &SessionInputRequest,
    answers: &InputAnswers,
) -> Result<(), SessionError> {
    validate_input_questions(request.questions())?;
    if !supported_questions(request) {
        return Err(SessionError::UnsupportedProfile);
    }
    if answers.len() != request.questions().len() {
        return Err(SessionError::InvalidInput);
    }
    for question in request.questions() {
        let values = answers
            .get(&question.id)
            .ok_or(SessionError::InvalidInput)?;
        if values.is_empty() || values.len() > 8 {
            return Err(SessionError::LimitExceeded);
        }
        let mut distinct = BTreeSet::new();
        for value in values {
            if value.trim().is_empty()
                || value.len() > 2048
                || value.contains('\0')
                || !distinct.insert(value)
                || (!question.is_other
                    && question.options.as_ref().is_some_and(|options| {
                        !options.iter().any(|option| option.label == *value)
                    }))
            {
                return Err(SessionError::InvalidInput);
            }
        }
    }
    // At this point allocation is bounded by 3 * 8 * 2048 text bytes, even if
    // JSON escaping expands them. The actual accepted map has its smaller cap.
    if serde_json::to_vec(answers)
        .map_err(|_| SessionError::InvalidInput)?
        .len()
        > 8192
    {
        return Err(SessionError::LimitExceeded);
    }
    Ok(())
}
pub fn input_answers_digest(
    request: &SessionInputRequest,
    answers: &InputAnswers,
) -> Result<String, SessionError> {
    validate_input_answers(request, answers)?;
    Ok(hash(
        &serde_json::to_vec(&(
            "codex-worker-input-answer-v1",
            request.request_digest(),
            answers,
        ))
        .map_err(|_| SessionError::InvalidInput)?,
    ))
}

#[derive(Debug, Clone)]
pub struct InputReplyMetadata {
    pub(super) owner: Arc<()>,
    pub(super) request: SessionInputRequest,
    pub(super) answers: InputAnswers,
    pub(super) answer_digest: String,
    pub(super) profile: SessionProfile,
    pub(super) profile_digest: String,
}
impl InputReplyMetadata {
    pub fn request(&self) -> &SessionInputRequest {
        &self.request
    }
    pub fn answers(&self) -> &InputAnswers {
        &self.answers
    }
    pub fn answer_digest(&self) -> &str {
        &self.answer_digest
    }
    pub fn profile(&self) -> &SessionProfile {
        &self.profile
    }
    pub fn profile_digest(&self) -> &str {
        &self.profile_digest
    }
}

#[derive(Debug)]
pub struct ValidatedInputRequest {
    pub(super) owner: Arc<()>,
    pub(super) request: SessionInputRequest,
    pub(super) profile: SessionProfile,
}
impl ValidatedInputRequest {
    pub fn request(&self) -> &SessionInputRequest {
        &self.request
    }
    pub fn profile(&self) -> &SessionProfile {
        &self.profile
    }
    pub fn matches_reply(&self, reply: &InputReplyMetadata) -> bool {
        Arc::ptr_eq(&self.owner, &reply.owner)
            && self.request == reply.request
            && self.profile == reply.profile
    }
}

/// Retains one original local submission; neither Clone nor Deserialize.
#[derive(Debug)]
pub struct InputReplyClaim {
    pub(super) owner: Arc<()>,
    pub(super) request_key: String,
    pub(super) wire_digest: String,
    pub(super) frame: Arc<OutboundFrame>,
}
impl InputReplyClaim {
    pub fn frame(&self) -> &OutboundFrame {
        &self.frame
    }
}
