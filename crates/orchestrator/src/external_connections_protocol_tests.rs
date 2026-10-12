use super::*;
use serde_json::json;
#[test]
fn raw_json_rejects_duplicate_fields_excess_depth_nodes_and_bytes() {
    assert!(json(br#"{"name":"a","name":"b"}"#, JSON_BYTES).is_err());
    let nested = format!("{}0{}", "[".repeat(65), "]".repeat(65));
    assert!(json(nested.as_bytes(), JSON_BYTES).is_err());
    let nodes = format!("[{}0]", "0,".repeat(NODES));
    assert!(json(nodes.as_bytes(), JSON_BYTES).is_err());
    assert_eq!(
        json(&vec![b' '; JSON_BYTES + 1], JSON_BYTES).unwrap_err(),
        WireError::Bound
    );
    assert_eq!(
        json(br#"{"x":[1,true,null]}"#, JSON_BYTES).unwrap(),
        json!({"x":[1,true,null]})
    );
}
#[test]
fn sse_chunks_preserve_single_original_message_without_reconnect_state() {
    let input=b"id: private-original\r\nretry: 1\r\nevent: message\r\ndata: {\"jsonrpc\":\"2.0\",\r\ndata: \"id\":1,\"result\":{}}\r\n\r\n";
    for size in 1..=input.len() {
        let mut decoder = ResponseBody::new(Content::Events);
        let mut out = Vec::new();
        for part in input.chunks(size) {
            out.extend(decoder.push(part).unwrap());
        }
        assert_eq!(out, [json!({"jsonrpc":"2.0","id":1,"result":{}})]);
        assert!(decoder.finish().unwrap().is_none());
    }
}
#[test]
fn sse_bounds_apply_before_ignored_lines_and_are_sticky() {
    let mut ignored = ResponseBody::new(Content::Events);
    assert_eq!(
        ignored.push(&vec![b':'; JSON_BYTES + 1]).unwrap_err(),
        WireError::Bound
    );
    assert!(ignored.push(b"\n\n").is_err());
    let mut events = ResponseBody::new(Content::Events);
    assert_eq!(
        events.push(&vec![b'\n'; EVENTS + 1]).unwrap_err(),
        WireError::Bound
    );
    let mut stream = ResponseBody::new(Content::Events);
    for _ in 0..4 {
        let mut chunk = vec![b':'; JSON_BYTES - 2];
        chunk.extend_from_slice(b"\n\n");
        stream.push(&chunk).unwrap();
    }
    assert_eq!(stream.push(b"\n").unwrap_err(), WireError::Bound);
}
#[test]
fn incomplete_wrong_event_and_expired_replies_never_become_complete() {
    let mut truncated = ResponseBody::new(Content::Events);
    assert!(truncated.push(b"data: {}\n").unwrap().is_empty());
    assert!(truncated.finish().is_err());
    let mut wrong = ResponseBody::new(Content::Events);
    assert!(wrong.push(b"event: arbitrary\ndata: {}\n\n").is_err());
    let mut deadline = ResponseBody::new(Content::Json);
    deadline.opened = Instant::now() - Duration::from_secs(61);
    assert_eq!(deadline.push(b"{}").unwrap_err(), WireError::Deadline);
}
#[test]
fn catalog_keeps_complete_sorted_declarations_and_rejects_partial_catalog() {
    let capture = Catalog::capture(
        &serde_json::to_vec(&json!({"tools":[
            {"name":"z","inputSchema":{},"annotations":{"future":"kept"},"unrecognized":{"x":1}},
            {"name":"a","description":"remote claim","inputSchema":{"type":"object"}}
        ]}))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(capture.declarations[0]["name"], "a");
    assert_eq!(capture.declarations[1]["unrecognized"], json!({"x":1}));
    for bad in [
        json!({"tools":[],"nextCursor":"more"}),
        json!({"tools":[{"name":"x","inputSchema":{}},{"name":"x","inputSchema":{}}]}),
        json!({"tools":[{"name":"bad\nname","inputSchema":{}}]}),
    ] {
        assert!(Catalog::capture(&serde_json::to_vec(&bad).unwrap()).is_err());
    }
}
