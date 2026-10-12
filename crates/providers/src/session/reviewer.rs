//! Fixed structured reviewer output. These bytes are untrusted proposals, never
//! evaluation, promotion, repository access, tool authority, or settlement.
use super::{Serialize, SessionError};
use serde::Deserialize;
use serde_json::{json, Value};
const MAX_OUTPUT_BYTES: usize = 24 * 1024;
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ReviewerProfile {
    version: u32,
}
impl ReviewerProfile {
    pub(super) fn fixed() -> Self {
        Self { version: 1 }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewerProposalRisk {
    Low,
    Medium,
    High,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewerProposal {
    pub title: String,
    pub rationale: String,
    pub text: String,
    pub confidence_basis_points: u16,
    pub risk: ReviewerProposalRisk,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewerResponse {
    pub version: u32,
    pub proposal: Option<ReviewerProposal>,
    pub omission: Option<String>,
}
impl ReviewerResponse {
    pub fn parse(bytes: &[u8]) -> Result<Self, SessionError> {
        if bytes.is_empty() || bytes.len() > MAX_OUTPUT_BYTES {
            return Err(SessionError::InvalidInput);
        }
        let shape: Value = serde_json::from_slice(bytes).map_err(|_| SessionError::InvalidInput)?;
        if !shape.as_object().is_some_and(|o| {
            o.len() == 3
                && ["version", "proposal", "omission"]
                    .iter()
                    .all(|key| o.contains_key(*key))
        }) {
            return Err(SessionError::InvalidInput);
        }
        // Deserialize from original bytes: duplicate and unknown fields refuse.
        let result: Self = serde_json::from_slice(bytes).map_err(|_| SessionError::InvalidInput)?;
        let valid_text = |s: &str, max| {
            !s.trim().is_empty()
                && s.len() <= max
                && !s
                    .chars()
                    .any(|v| v.is_control() && !matches!(v, '\n' | '\t' | '\r'))
        };
        if result.version != 1
            || match (&result.proposal, &result.omission) {
                (Some(p), None) => {
                    !valid_text(&p.title, 240)
                        || !valid_text(&p.rationale, 4096)
                        || !valid_text(&p.text, 16 * 1024)
                        || p.confidence_basis_points > 10000
                }
                (None, Some(reason)) => !valid_text(reason, 1024),
                _ => true,
            }
        {
            return Err(SessionError::InvalidInput);
        }
        Ok(result)
    }
}
pub(super) fn output_schema() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["version","proposal","omission"],"properties":{
        "version":{"type":"integer","const":1},
        "proposal":{"anyOf":[{"type":"null"},{"type":"object","additionalProperties":false,"required":["title","rationale","text","confidenceBasisPoints","risk"],"properties":{
            "title":{"type":"string","minLength":1,"maxLength":240},"rationale":{"type":"string","minLength":1,"maxLength":4096},
            "text":{"type":"string","minLength":1,"maxLength":16384},"confidenceBasisPoints":{"type":"integer","minimum":0,"maximum":10000},
            "risk":{"type":"string","enum":["low","medium","high"]}}}]},
        "omission":{"anyOf":[{"type":"null"},{"type":"string","minLength":1,"maxLength":1024}]}}})
}
#[cfg(test)]
mod tests {
    use super::*;
    fn profile() -> super::super::SessionProfile {
        super::super::SessionProfile::new(
            crate::ProviderKind::Codex,
            "0.153.4".into(),
            "a".repeat(64),
            "/tmp/reviewer-fixture".into(),
            "fixture".into(),
            super::super::SessionAccess::ReadOnly,
        )
        .unwrap()
    }
    fn initialized(profile: super::super::SessionProfile) -> super::super::CodexSession {
        let mut session = super::super::CodexSession::new(profile).unwrap();
        session.initialize("fixture").unwrap();
        session
            .receive(br#"{"id":0,"result":{"userAgent":"fixture"}}"#)
            .unwrap();
        session.initialized_notification().unwrap();
        session
    }
    #[test]
    fn fixed_reviewer_protocol_uses_never_ephemeral_and_typed_output_without_changing_ordinary_bytes(
    ) {
        let original = profile();
        let serialized = serde_json::to_value(&original).unwrap();
        assert!(serialized.get("learning_review").is_none());
        let restricted = original.clone().with_codex_learning_review_v1().unwrap();
        assert_ne!(original.digest(), restricted.digest());
        assert!(restricted.clone().with_codex_supervisor_reads_v1().is_err());
        assert!(restricted
            .clone()
            .with_codex_worker_context_reads_v1()
            .is_err());
        let mut session = initialized(restricted.clone());
        assert!(session.open_session(Some("old-session")).is_err());
        let open = session.open_session(None).unwrap();
        let value: Value = serde_json::from_slice(open.bytes()).unwrap();
        assert_eq!(value["params"]["approvalPolicy"], "never");
        assert_eq!(value["params"]["ephemeral"], true);
        assert_eq!(value["params"]["dynamicTools"], json!([]));
        session.receive(br#"{"id":1,"result":{"thread":{"id":"review-session"},"cwd":"/tmp/reviewer-fixture","model":"fixture","modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"never","approvalsReviewer":"user"}}"#).unwrap();
        let frame = session
            .start_turn(
                super::super::TurnIntent::new(
                    super::super::TurnBinding {
                        core_instance: "native-core".into(),
                        core_generation: 1,
                        run_id: uuid::Uuid::nil().to_string(),
                        action_id: uuid::Uuid::new_v4().to_string(),
                        dispatch_id: uuid::Uuid::new_v4().to_string(),
                        authority_digest: "b".repeat(64),
                    },
                    &restricted,
                    "Redacted immutable source".into(),
                    uuid::Uuid::new_v4().to_string(),
                )
                .unwrap(),
            )
            .unwrap();
        let request: Value = serde_json::from_slice(frame.bytes()).unwrap();
        assert_eq!(request["params"]["approvalPolicy"], "never");
        assert_eq!(request["params"]["outputSchema"], output_schema());
        let mut ordinary = initialized(original);
        let ordinary: Value =
            serde_json::from_slice(ordinary.open_session(None).unwrap().bytes()).unwrap();
        assert_eq!(ordinary["params"]["approvalPolicy"], "untrusted");
        assert!(ordinary["params"].get("ephemeral").is_none());
    }
    #[test]
    fn reviewer_rejects_relaxed_start_settings_and_duplicate_response_keys() {
        for reply in [
            br#"{"id":1,"result":{"thread":{"id":"review-session"},"cwd":"/tmp/reviewer-fixture","model":"fixture","modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}"#.as_slice(),
            br#"{"id":1,"id":1,"result":{"thread":{"id":"review-session"}}}"#.as_slice(),
        ] {
            let mut session = initialized(profile().with_codex_learning_review_v1().unwrap());
            session.open_session(None).unwrap();
            assert!(session.receive(reply).is_err());
            assert!(session.open_session(None).is_err());
        }
    }
    #[test]
    fn proposal_is_bounded_and_cannot_add_tools_or_authority() {
        let body = json!({"version":1,"proposal":{"title":"Keep evidence","rationale":"A repeated correction","text":"Retain the original source.","confidenceBasisPoints":6000,"risk":"low"},"omission":null});
        let mut bytes = serde_json::to_vec(&body).unwrap();
        assert!(ReviewerResponse::parse(&bytes).unwrap().proposal.is_some());
        for (field, value) in [
            ("tools", json!(["shell"])),
            ("promote", json!(true)),
            ("evaluation", json!("passed")),
        ] {
            let mut altered = body.clone();
            altered[field] = value;
            assert!(ReviewerResponse::parse(&serde_json::to_vec(&altered).unwrap()).is_err());
        }
        bytes = br#"{"version":1,"version":1,"proposal":null,"omission":"No supported proposal"}"#
            .to_vec();
        assert!(ReviewerResponse::parse(&bytes).is_err());
        assert!(ReviewerResponse::parse(&vec![b' '; MAX_OUTPUT_BYTES + 1]).is_err());
        assert!(ReviewerResponse::parse(
            br#"{"version":1,"proposal":null,"omission":"Insufficient evidence"}"#
        )
        .is_ok());
    }
}
