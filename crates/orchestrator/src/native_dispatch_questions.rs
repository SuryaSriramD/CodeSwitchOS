//! Durable safe view of a genuine original-worker input request. This module has
//! no response builder, execution owner or authority-restoring constructor.
use super::*;
use codeswitch_providers::{
    session::{validate_input_questions, InputQuestion, SessionInputRequest},
    RequestId,
};
const MAX_SAFE_PAYLOAD: usize = 6000;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Identity {
    request_id: RequestId,
    native_session_id: String,
    native_turn_id: String,
    item_id: String,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Content {
    FullSafe,
    UnavailableSensitive,
    UnavailableSize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation {
    version: u8,
    source_sequence: u64,
    request_digest: String,
    identity_digest: String,
    identity: Option<Identity>,
    question_count: usize,
    secret_question_count: usize,
    is_blocking: bool,
    auto_resolution_ms: Option<u64>,
    content: Content,
    questions: Option<Vec<InputQuestion>>,
    untrusted_data: bool,
    response_available: bool,
    answer_sent: bool,
}
fn as_value(v: &impl Serialize) -> Result<Value> {
    serde_json::to_value(v).map_err(persistence)
}
fn hash(v: &impl Serialize) -> Result<String> {
    Ok(digest(&serde_json::to_vec(v).map_err(persistence)?))
}
fn size(v: &Value) -> Result<usize> {
    Ok(serde_json::to_vec(v).map_err(persistence)?.len())
}
pub(super) fn observed(source_sequence: u64, request: &SessionInputRequest) -> Result<Value> {
    let identity = Identity {
        request_id: request.request_id().clone(),
        native_session_id: request.native_session_id().into(),
        native_turn_id: request.native_turn_id().into(),
        item_id: request.item_id().into(),
    };
    let identity_value = as_value(&identity)?;
    let raw_questions = as_value(&request.questions())?;
    let safe_identity = redact_value(&identity_value) == identity_value;
    let safe_questions = redact_value(&raw_questions) == raw_questions;
    let mut out = Observation {
        version: 1,
        source_sequence,
        request_digest: request.request_digest().into(),
        identity_digest: hash(&identity)?,
        identity: safe_identity.then_some(identity),
        question_count: request.questions().len(),
        secret_question_count: request.questions().iter().filter(|q| q.is_secret).count(),
        is_blocking: request.is_blocking(),
        auto_resolution_ms: request.auto_resolution_ms(),
        content: if safe_identity && safe_questions {
            Content::FullSafe
        } else {
            Content::UnavailableSensitive
        },
        questions: (safe_identity && safe_questions).then(|| request.questions().to_vec()),
        untrusted_data: true,
        response_available: false,
        answer_sent: false,
    };
    let mut value = as_value(&out)?;
    if size(&value)? > MAX_SAFE_PAYLOAD {
        out.questions = None;
        out.content = Content::UnavailableSize;
        value = as_value(&out)?;
    }
    validate(&value)?;
    Ok(value)
}
/// Call only after authenticating the original native observation/parent scope.
/// Stored request data cannot create an answer or a live session request.
pub(crate) fn validate(value: &Value) -> Result<()> {
    if size(value)? > MAX_SAFE_PAYLOAD || redact_value(value) != *value {
        return Err(denied("Invalid typed input-request observation"));
    }
    let o: Observation = serde_json::from_value(value.clone())
        .map_err(|_| denied("Invalid typed input-request observation"))?;
    let hex = |s: &str| {
        s.len() == 64
            && s.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    };
    let id = |s: &str| {
        !s.is_empty()
            && s.len() <= 256
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
    };
    if o.version != 1
        || o.source_sequence == 0
        || !hex(&o.request_digest)
        || !hex(&o.identity_digest)
        || !(1..=3).contains(&o.question_count)
        || o.secret_question_count > o.question_count
        || !o.untrusted_data
        || o.response_available
        || o.answer_sent
    {
        return Err(denied("Invalid typed input-request observation"));
    }
    if let Some(i) = &o.identity {
        if !id(&i.native_session_id)
            || !id(&i.native_turn_id)
            || !id(&i.item_id)
            || matches!(&i.request_id,RequestId::Text(s) if !id(s))
            || hash(i)? != o.identity_digest
        {
            return Err(denied("Invalid typed input-request identity"));
        }
    }
    match (&o.content, &o.questions) {
        (Content::FullSafe, Some(q))
            if o.identity.is_some()
                && q.len() == o.question_count
                && q.iter().filter(|q| q.is_secret).count() == o.secret_question_count =>
        {
            validate_input_questions(q)
                .map_err(|_| denied("Invalid typed input-request questions"))?;
        }
        (Content::UnavailableSensitive | Content::UnavailableSize, None) => {}
        _ => return Err(denied("Invalid typed input-request content availability")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    // Inert stored-shape fixture only. It cannot construct SessionInputRequest,
    // a native owner, or an authenticated source command.
    fn safe() -> Value {
        let identity = Identity {
            request_id: RequestId::Text("original-request".into()),
            native_session_id: "thread".into(),
            native_turn_id: "turn".into(),
            item_id: "item".into(),
        };
        json!({"version":1,"sourceSequence":7,"requestDigest":"a".repeat(64),"identityDigest":hash(&identity).unwrap(),
            "identity":identity,"questionCount":1,"secretQuestionCount":0,"isBlocking":true,"autoResolutionMs":null,
            "content":"fullSafe","questions":[{"id":"direction","header":"Direction","question":"Which direction?",
                "isOther":true,"isSecret":false,"options":[{"label":"Inspect","description":"Review original evidence"}]}],
            "untrustedData":true,"responseAvailable":false,"answerSent":false})
    }
    #[test]
    fn safe_observation_shape_rejects_identity_content_and_authority_substitution() {
        validate(&safe()).unwrap();
        for field in ["responseAvailable", "answerSent", "untrustedData"] {
            let mut changed = safe();
            changed[field] = json!(field != "untrustedData");
            assert!(validate(&changed).is_err(), "accepted {field}");
        }
        let mut changed = safe();
        changed["identity"]["requestId"] = json!("another-request");
        assert!(validate(&changed).is_err());
        let mut changed = safe();
        changed["questions"][0]["question"] = json!("api_key=fixturesecret0123456789");
        assert!(validate(&changed).is_err());
        let mut changed = safe();
        changed["questions"][0]["options"][0]["label"] = json!("x".repeat(257));
        assert!(validate(&changed).is_err());
    }
    #[test]
    fn unavailable_content_cannot_carry_clipped_choices_or_claim_full_safe_detail() {
        for availability in ["unavailableSensitive", "unavailableSize"] {
            let mut v = safe();
            v["content"] = json!(availability);
            assert!(validate(&v).is_err());
            v["questions"] = Value::Null;
            validate(&v).unwrap();
            v["content"] = json!("fullSafe");
            assert!(validate(&v).is_err());
        }
        let mut v = safe();
        v["questions"][0]["question"] = json!("x".repeat(MAX_SAFE_PAYLOAD));
        assert!(validate(&v).is_err());
    }
}
