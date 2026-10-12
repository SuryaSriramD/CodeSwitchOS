//! Pinned protocol identity fixtures only; no runtime, grant or native output
//! capability is constructed by these tests.
use super::*;
use serde_json::json;
#[test]
fn original_turn_must_be_correlated_before_completed_item_is_interpreted() {
    let mut turn = None;
    let completed = json!({"method":"item/completed","params":{"threadId":"original-session","turnId":"native-turn","item":{"id":"item","type":"agentMessage","text":"exact text"}}});
    assert!(inspect_frame(&completed, "original-session", &mut turn).is_err());
    assert_eq!(
        inspect_frame(
            &json!({"id":4,"result":{"turn":{"id":"native-turn"}}}),
            "original-session",
            &mut turn
        )
        .unwrap(),
        (1, false)
    );
    assert_eq!(
        inspect_frame(&completed, "original-session", &mut turn).unwrap(),
        (2, false)
    );
    let mut foreign = completed.clone();
    foreign["params"]["threadId"] = json!("different-session");
    assert!(inspect_frame(&foreign, "original-session", &mut turn).is_err());
    foreign = completed.clone();
    foreign["params"]["turnId"] = json!("different-turn");
    assert!(inspect_frame(&foreign, "original-session", &mut turn).is_err());
    assert!(inspect_frame(
        &json!({"id":4,"result":{"turn":{"id":"different-turn"}}}),
        "original-session",
        &mut turn
    )
    .is_err());
    assert!(inspect_frame(
        &json!({"id":2,"result":{"account":"private"}}),
        "original-session",
        &mut turn
    )
    .is_err());
}
#[test]
fn requests_unknown_effects_and_provider_command_claims_remain_unresolved() {
    let mut turn = Some("native-turn".into());
    for method in [
        "item/tool/call",
        "item/commandExecution/requestApproval",
        "serverRequest/resolved",
        "future/method",
    ] {
        let value = json!({"method":method,"params":{"threadId":"original-session","turnId":"native-turn"}});
        assert_eq!(
            inspect_frame(&value, "original-session", &mut turn).unwrap(),
            (1, true)
        );
    }
    for kind in ["commandExecution", "fileChange", "dynamicToolCall"] {
        let value = json!({"method":"item/completed","params":{"threadId":"original-session","turnId":"native-turn","item":{"id":"item","type":kind}}});
        let expected = if kind == "dynamicToolCall" { 1 } else { 2 };
        assert_eq!(
            inspect_frame(&value, "original-session", &mut turn).unwrap(),
            (expected, true)
        );
    }
}
#[test]
fn partial_utf8_carry_remains_bounded_until_the_original_frame_finishes() {
    let bytes="{\"method\":\"turn/started\",\"params\":{\"threadId\":\"original-session\",\"turn\":{\"id\":\"native-🙂\"}}}\r\n".as_bytes();
    let mut decoder = JsonLineDecoder::default();
    let mut frames = vec![];
    for chunk in bytes.chunks(1) {
        frames.extend(decoder.push(chunk).unwrap());
        assert!(decoder.retained_bytes() >= decoder.pending_bytes());
    }
    assert_eq!(frames.len(), 1);
    assert_eq!(decoder.pending_bytes(), 0);
    decoder.finish().unwrap();
    let mut turn = None;
    assert_eq!(
        inspect_frame(
            &serde_json::from_slice(&frames[0]).unwrap(),
            "original-session",
            &mut turn
        )
        .unwrap(),
        (1, false)
    );
    assert_eq!(turn.as_deref(), Some("native-🙂"));
}

#[test]
fn decoded_node_amplification_is_refused_before_materializing_a_value_tree() {
    let compact = format!("{{\"array\":[{}]}}", vec!["0"; 5000].join(","));
    assert!(compact.len() < 16 * 1024);
    assert!(budget::parse(compact.as_bytes(), 0).is_err());
    let valid=br#"{"method":"item/completed","params":{"threadId":"original-session","turnId":"native-turn","item":{"id":"item","type":"agentMessage","text":"bounded"}}}"#;
    assert_eq!(
        budget::parse(valid, 0).unwrap(),
        serde_json::from_slice::<Value>(valid).unwrap()
    );
    assert!(budget::parse(valid, RESERVE).is_err());
}
