//! Pure projection of one authenticated historical Codex callback pair.
//! The caller obtains the pair and raw value through their original native
//! evidence reads. This parser supplies no current authority or completeness
//! claim and never reconstructs questions from prose or nested resume history.
use codeswitch_orchestrator::{
    chat_evidence::{ChatEvidenceData, RawChatEvidence},
    chat_evidence_outbox::OrderedChatObservations,
    Provider,
};
use serde::Serialize;
use serde_json::Value;

const MAX_ID_BYTES: usize = 1024;
const MAX_QUESTIONS: usize = 3;
const MAX_TITLE_BYTES: usize = 4096;
const MAX_OPTIONS: usize = 8;
const MAX_OPTION_BYTES: usize = 1000;
const MAX_QUESTION_BYTES: usize = 16 * 1024;
const SUPPORTED_REDACTION_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ParsedAsyncQuestion {
    pub native_thread_id: String,
    pub native_turn_id: String,
    pub item_id: String,
    pub text: String,
    pub questions: Vec<ParsedQuestion>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ParsedQuestion {
    pub title: String,
    pub options: Option<Vec<String>>,
}

pub(super) fn parse_question(
    pair: &OrderedChatObservations,
    raw: &Value,
) -> Result<Option<ParsedAsyncQuestion>, String> {
    // Ordinary messages remain ordinary, including their fallback prose. A
    // nested item from thread/resume is not an original completion callback.
    if raw.get("method").and_then(Value::as_str) != Some("item/completed") {
        return Ok(None);
    }
    let item = &raw["params"]["item"];
    if item.get("type").and_then(Value::as_str) != Some("agentMessage")
        || item.get("delivery").and_then(Value::as_str) != Some("async")
    {
        return Ok(None);
    }
    let questions = match item.get("questions") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(values)) if values.is_empty() => return Ok(None),
        Some(Value::Array(values)) if values.len() <= MAX_QUESTIONS => values,
        _ => return Err("Asynchronous question metadata is invalid or exceeds its limit.".into()),
    };

    if !matches!(&pair.first.data, ChatEvidenceData::ProviderObservation { name, summary }
        if name == "providerProtocol" && summary == "item/completed")
    {
        return Err("The original question protocol observation is unavailable.".into());
    }
    let ChatEvidenceData::AssistantMessage {
        text: observed_text,
        complete: true,
    } = &pair.second.data
    else {
        return Err("The question has no matching completed assistant message.".into());
    };
    if pair.first.format != 1
        || pair.second.format != 1
        || pair.first.identity.provider != Provider::Codex
        || pair.first.identity.run_id.is_none_or(|id| id.is_nil())
        || serde_json::to_value(&pair.first.identity)
            .map_err(|_| "Question provenance could not be compared.")?
            != serde_json::to_value(&pair.second.identity)
                .map_err(|_| "Question provenance could not be compared.")?
    {
        return Err("The question observations have different or unsupported provenance.".into());
    }
    if pair.first.normalized_redacted || pair.second.normalized_redacted {
        return Err("Redacted question evidence cannot provide interactive controls.".into());
    }
    if !matches!(&pair.first.raw, RawChatEvidence::Captured {
        redacted: false, redaction_version, ..
    } if *redaction_version == SUPPORTED_REDACTION_VERSION)
    {
        return Err("Original unredacted question JSON is unavailable.".into());
    }

    let item_id = identifier(item.get("id"))?;
    let native_thread_id = identifier(raw["params"].get("threadId"))?;
    let native_turn_id = identifier(raw["params"].get("turnId"))?;
    if pair.first.source_event_id.as_deref() != Some(item_id)
        || pair.second.source_event_id.as_deref() != Some(item_id)
        || pair.first.identity.native_session_id.as_deref() != Some(native_thread_id)
    {
        return Err("The question belongs to another native message or conversation.".into());
    }
    let text = item
        .get("text")
        .and_then(Value::as_str)
        .ok_or("The original question message text is unavailable.")?;
    if text != observed_text {
        return Err("The question text differs from its completed assistant message.".into());
    }

    let mut total = 0usize;
    let mut parsed = Vec::with_capacity(questions.len());
    for question in questions {
        let object = question
            .as_object()
            .ok_or("Each asynchronous question must be an object.")?;
        let title = question_text(object.get("title"), MAX_TITLE_BYTES)?;
        add_question_bytes(&mut total, title.len())?;
        let options = match object.get("options") {
            None | Some(Value::Null) => None,
            Some(Value::Array(values)) if values.len() <= MAX_OPTIONS => {
                let mut options = Vec::with_capacity(values.len());
                for value in values {
                    let option = question_text(Some(value), MAX_OPTION_BYTES)?;
                    add_question_bytes(&mut total, option.len())?;
                    options.push(option.to_owned());
                }
                Some(options)
            }
            _ => return Err("Asynchronous question options are invalid or too numerous.".into()),
        };
        parsed.push(ParsedQuestion {
            title: title.to_owned(),
            options,
        });
    }
    Ok(Some(ParsedAsyncQuestion {
        native_thread_id: native_thread_id.to_owned(),
        native_turn_id: native_turn_id.to_owned(),
        item_id: item_id.to_owned(),
        text: text.to_owned(),
        questions: parsed,
    }))
}

fn identifier(value: Option<&Value>) -> Result<&str, String> {
    value
        .and_then(Value::as_str)
        .filter(|value| {
            !value.trim().is_empty()
                && value.len() <= MAX_ID_BYTES
                && !value.chars().any(char::is_control)
        })
        .ok_or_else(|| "The original native question identity is invalid.".into())
}

fn question_text(value: Option<&Value>, limit: usize) -> Result<&str, String> {
    value
        .and_then(Value::as_str)
        .filter(|value| {
            !value.trim().is_empty()
                && value.len() <= limit
                && !value
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        })
        .ok_or_else(|| "Question text is empty, malformed or exceeds its UTF-8 byte limit.".into())
}

fn add_question_bytes(total: &mut usize, bytes: usize) -> Result<(), String> {
    *total = total
        .checked_add(bytes)
        .filter(|value| *value <= MAX_QUESTION_BYTES)
        .ok_or("Question content exceeds its combined UTF-8 byte limit.")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_orchestrator::chat_evidence::{ChatEvidenceEvent, ChatEvidenceIdentity};
    use codeswitch_storage::BlobRef;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use uuid::Uuid;

    fn fixture() -> (OrderedChatObservations, Value) {
        let retained: Value = serde_json::from_str(include_str!(
            "../../../../docs/verification/product-completion-20261005/codex-attempt1-export/async-question-frames.json"
        ))
        .unwrap();
        let raw = retained[1]["frame"].clone();
        let identity = ChatEvidenceIdentity {
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            originating_request_id: Uuid::new_v4(),
            run_id: Some(Uuid::new_v4()),
            provider: Provider::Codex,
            native_session_id: Some(raw["params"]["threadId"].as_str().unwrap().into()),
            account_binding: None,
            runtime_version: None,
            runtime_fingerprint: None,
            requested_model: None,
            effective_model: None,
            requested_effort: None,
            effective_effort: None,
            admission_id: None,
        };
        let first = ChatEvidenceEvent {
            format: 1,
            command_id: Uuid::new_v4(),
            event_id: Uuid::new_v4(),
            conversation_sequence: 15,
            identity: identity.clone(),
            source_event_id: Some(raw["params"]["item"]["id"].as_str().unwrap().into()),
            core_instance: Uuid::new_v4(),
            core_generation: 1,
            recorded_at: "2026-10-05T00:00:00Z".into(),
            data: ChatEvidenceData::ProviderObservation {
                name: "providerProtocol".into(),
                summary: "item/completed".into(),
            },
            normalized_redacted: false,
            raw: RawChatEvidence::Captured {
                blob: BlobRef {
                    hash: retained[1]["sha256"].as_str().unwrap().into(),
                    size: 557,
                },
                redacted: false,
                redaction_version: SUPPORTED_REDACTION_VERSION,
            },
        };
        let second = ChatEvidenceEvent {
            command_id: Uuid::new_v4(),
            event_id: Uuid::new_v4(),
            conversation_sequence: 16,
            identity,
            data: ChatEvidenceData::AssistantMessage {
                text: raw["params"]["item"]["text"].as_str().unwrap().into(),
                complete: true,
            },
            raw: RawChatEvidence::Unavailable {
                reason: "Normalized observation".into(),
            },
            ..first.clone()
        };
        (
            OrderedChatObservations {
                first,
                second,
                first_stage_revision: 25,
                lifecycle_generation: 0,
            },
            raw,
        )
    }

    #[test]
    fn installed_original_async_question_preserves_exact_metadata() {
        let (pair, raw) = fixture();
        let bytes = serde_json::to_vec(&raw).unwrap();
        assert_eq!(bytes.len(), 557);
        assert_eq!(
            format!("{:x}", Sha256::digest(bytes)),
            "76c5f44a4276af3870d8c3fabc25e0eb48a24bf0a278c2e2829eb2bb705ea607"
        );
        let parsed = parse_question(&pair, &raw).unwrap().unwrap();
        assert_eq!(
            parsed.native_thread_id,
            "01a10cbe-a040-7800-9499-f62c5f98b845"
        );
        assert_eq!(
            parsed.native_turn_id,
            "01a10cc0-c511-7091-bce4-539aa1e5e734"
        );
        assert_eq!(parsed.item_id, "call_y0XjD7FYTohUlIlrkqRxBHh1");
        assert_eq!(parsed.text, raw["params"]["item"]["text"].as_str().unwrap());
        assert_eq!(
            parsed.questions,
            vec![ParsedQuestion {
                title: "How do you assess the one-line arithmetic fix (`return a + b`)?".into(),
                options: Some(vec!["Reviewed".into(), "Needs changes".into()]),
            }]
        );
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["nativeTurnId"],
            raw["params"]["turnId"]
        );
    }

    #[test]
    fn ordinary_and_nested_messages_do_not_create_question_controls() {
        for variant in 0..8 {
            let (mut pair, mut raw) = fixture();
            // None is decided before demanding question-specific proof.
            pair.first.normalized_redacted = true;
            match variant {
                0 => {
                    raw["params"]["item"]
                        .as_object_mut()
                        .unwrap()
                        .remove("questions");
                }
                1 => raw["params"]["item"]["questions"] = Value::Null,
                2 => raw["params"]["item"]["questions"] = json!([]),
                3 => raw["params"]["item"]["delivery"] = Value::Null,
                4 => raw["params"]["item"]["delivery"] = json!("sync"),
                5 => raw["method"] = json!("item/started"),
                6 => raw["params"]["item"]["type"] = json!("reasoning"),
                _ => {
                    raw = json!({"id":3,"result":{"thread":{"turns":[{"items":[raw["params"]["item"].clone()]}]}}})
                }
            }
            assert_eq!(
                parse_question(&pair, &raw).unwrap(),
                None,
                "variant {variant}"
            );
        }
    }

    #[test]
    fn claimed_async_metadata_requires_original_matching_evidence() {
        for variant in 0..13 {
            let (mut pair, mut raw) = fixture();
            match variant {
                0 => {
                    pair.first.data = ChatEvidenceData::ProviderObservation {
                        name: "providerProtocol".into(),
                        summary: "item/started".into(),
                    }
                }
                1 => {
                    pair.second.data = ChatEvidenceData::AssistantMessage {
                        text: raw["params"]["item"]["text"].as_str().unwrap().into(),
                        complete: false,
                    }
                }
                2 => pair.second.identity.turn_id = Uuid::new_v4(),
                3 => pair.second.identity.run_id = Some(Uuid::new_v4()),
                4 => pair.first.source_event_id = Some("another-item".into()),
                5 => pair.second.source_event_id = None,
                6 => raw["params"]["threadId"] = json!("another-thread"),
                7 => raw["params"]["item"]["text"] = json!("Changed fallback text"),
                8 => pair.first.identity.run_id = None,
                9 => {
                    pair.first.identity.provider = Provider::Claude;
                    pair.second.identity = pair.first.identity.clone();
                }
                10 => pair.second.identity.originating_request_id = Uuid::new_v4(),
                11 => pair.second.format = 2,
                _ => pair.second.identity.project_id = Uuid::new_v4(),
            }
            assert!(parse_question(&pair, &raw).is_err(), "variant {variant}");
        }
    }

    #[test]
    fn redacted_missing_or_unknown_version_evidence_is_unavailable() {
        for variant in 0..6 {
            let (mut pair, raw) = fixture();
            match variant {
                0 => pair.first.normalized_redacted = true,
                1 => pair.second.normalized_redacted = true,
                2 => {
                    if let RawChatEvidence::Captured { redacted, .. } = &mut pair.first.raw {
                        *redacted = true;
                    }
                }
                3 => {
                    if let RawChatEvidence::Captured {
                        redaction_version, ..
                    } = &mut pair.first.raw
                    {
                        *redaction_version = 2;
                    }
                }
                4 => {
                    pair.first.raw = RawChatEvidence::Omitted {
                        reason: "Not retained".into(),
                    }
                }
                _ => {
                    pair.first.raw = RawChatEvidence::Unavailable {
                        reason: "Historical snapshot".into(),
                    }
                }
            }
            assert!(parse_question(&pair, &raw).is_err(), "variant {variant}");
        }
    }

    #[test]
    fn every_native_identity_is_nonempty_bounded_and_control_free() {
        for field in ["threadId", "turnId", "id"] {
            for invalid in [
                json!(""),
                json!(" \t"),
                json!("id\ncontinued"),
                json!("id\u{7f}"),
                json!("x".repeat(MAX_ID_BYTES + 1)),
                json!(false),
                Value::Null,
            ] {
                let (mut pair, mut raw) = fixture();
                if field == "id" {
                    raw["params"]["item"][field] = invalid.clone();
                    pair.first.source_event_id = invalid.as_str().map(str::to_owned);
                    pair.second.source_event_id = pair.first.source_event_id.clone();
                } else {
                    raw["params"][field] = invalid.clone();
                    if field == "threadId" {
                        pair.first.identity.native_session_id = invalid.as_str().map(str::to_owned);
                        pair.second.identity = pair.first.identity.clone();
                    }
                }
                assert!(
                    parse_question(&pair, &raw).is_err(),
                    "accepted invalid {field}"
                );
            }
        }
    }

    #[test]
    fn malformed_or_oversized_questions_are_not_partially_projected() {
        for questions in [
            json!("question"),
            json!([null]),
            json!([{"title":false}]),
            json!([{"title":"   "}]),
            json!([{"title":"Question","options":"A"}]),
            json!([{"title":"Question","options":[false]}]),
            json!([{"title":"Question","options":[""]}]),
            json!([{"title":"Question","options":["A",null]}]),
            json!([{"title":"x".repeat(MAX_TITLE_BYTES + 1)}]),
            json!([{"title":"Question","options":["x".repeat(MAX_OPTION_BYTES + 1)]}]),
            json!([{"title":"Question","options":vec!["A"; MAX_OPTIONS + 1]}]),
            json!(vec![json!({"title":"Question"}); MAX_QUESTIONS + 1]),
            json!([{"title":"ok\u{0}hidden"}]),
        ] {
            let (pair, mut raw) = fixture();
            raw["params"]["item"]["questions"] = questions;
            assert!(parse_question(&pair, &raw).is_err());
        }
    }

    #[test]
    fn question_limits_count_utf8_bytes_and_preserve_untruncated_strings() {
        let (pair, mut raw) = fixture();
        let title = "é".repeat(MAX_TITLE_BYTES / 2);
        let option = "é".repeat(MAX_OPTION_BYTES / 2);
        raw["params"]["item"]["questions"] = json!([
            {"title":title,"options":[option]},
            {"title":" Free text\nwith context ","options":null},
            {"title":"No options"},
        ]);
        let parsed = parse_question(&pair, &raw).unwrap().unwrap();
        assert_eq!(parsed.questions[0].title, title);
        assert_eq!(parsed.questions[0].options.as_ref().unwrap(), &vec![option]);
        assert_eq!(parsed.questions[1].title, " Free text\nwith context ");
        assert_eq!(parsed.questions[1].options, None);
        assert_eq!(parsed.questions[2].options, None);
        raw["params"]["item"]["questions"][0]["title"] = json!(format!("{title}é"));
        assert!(parse_question(&pair, &raw).is_err());
    }

    #[test]
    fn total_question_content_has_an_exact_bound_independent_of_count() {
        let (pair, mut raw) = fixture();
        raw["params"]["item"]["questions"] = json!([
            {"title":"a".repeat(4096),"options":vec!["b".repeat(1000);8]},
            {"title":"c".repeat(4096),"options":["d".repeat(192)]},
        ]);
        assert!(parse_question(&pair, &raw).unwrap().is_some());
        raw["params"]["item"]["questions"][1]["options"][0] = json!("d".repeat(193));
        assert!(parse_question(&pair, &raw).is_err());
    }
}
