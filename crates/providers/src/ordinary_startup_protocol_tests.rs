use super::*;

fn new_exchange() -> MetadataExchange {
    MetadataExchange::new(
        Path::new("/fixture/provider-home"),
        Path::new("/fixture/work"),
    )
    .unwrap()
}
fn configuration() -> Value {
    let mut features = Map::new();
    for feature in recipe::DISABLED_FEATURES {
        features.insert((*feature).into(), false.into());
    }
    features.insert("skip_host_skill_discovery".into(), true.into());
    json!({"config":{"model_provider":"openai","forced_login_method":"chatgpt","cli_auth_credentials_store":"file",
        "sandbox_mode":"read-only","approval_policy":"never","web_search":"disabled","model_providers":{},"mcp_servers":{},"hooks":{},
        "analytics":{"enabled":false},"features":features},"origins":{},"layers":null})
}
fn result(input: &MetadataInput) -> Option<Value> {
    let frame: Value = serde_json::from_slice(input.bytes()).unwrap();
    let value = match frame["method"].as_str().unwrap() {
        "initialize" => {
            json!({"codexHome":"/fixture/provider-home","platformFamily":"unix","platformOs":"macos","userAgent":"fixture/0.153.4"})
        }
        "initialized" => return None,
        "account/read" => json!({"account":null,"requiresOpenaiAuth":true}),
        "config/read" => configuration(),
        _ => panic!("metadata must never issue another method"),
    };
    Some(json!({"id":frame["id"],"result":value}))
}
fn reply(exchange: &mut MetadataExchange, value: &Value) -> Result<(), MetadataError> {
    let mut bytes = serde_json::to_vec(value).unwrap();
    bytes.push(b'\n');
    exchange.observe_stdout(&bytes)
}
fn advance(exchange: &mut MetadataExchange) -> MetadataInput {
    let input = exchange.next_input().unwrap().expect("fixed next input");
    exchange
        .input_written(input.sequence(), input.bytes().len())
        .unwrap();
    if let Some(value) = result(&input) {
        reply(exchange, &value).unwrap();
    }
    input
}
fn before_config() -> MetadataExchange {
    let mut exchange = new_exchange();
    for _ in 0..3 {
        advance(&mut exchange);
    }
    exchange
}

#[test]
fn complete_signed_out_exchange_is_fixed_bounded_evidence_without_authority() {
    let mut exchange = new_exchange();
    let mut methods = Vec::new();
    for _ in 0..5 {
        let input = exchange.next_input().unwrap().unwrap();
        let frame: Value = serde_json::from_slice(input.bytes()).unwrap();
        methods.push(frame["method"].as_str().unwrap().to_owned());
        if frame["method"] == "account/read" {
            assert_eq!(frame["params"], json!({"refreshToken":false}));
        }
        if frame["method"] == "config/read" {
            assert_eq!(
                frame["params"],
                json!({"includeLayers":false,"cwd":"/fixture/work"})
            );
        }
        exchange
            .input_written(input.sequence(), input.bytes().len())
            .unwrap();
        if let Some(value) = result(&input) {
            let mut bytes = serde_json::to_vec(&value).unwrap();
            bytes.push(b'\n');
            for byte in bytes {
                exchange.observe_stdout(&[byte]).unwrap();
            }
        }
    }
    assert_eq!(
        methods,
        [
            "initialize",
            "initialized",
            "account/read",
            "config/read",
            "account/read"
        ]
    );
    let summary = exchange.finish().unwrap();
    assert_eq!(summary.input_frames_written, 5);
    assert!(summary.signed_out_before_and_after && !summary.execution_available);
    let serialized = serde_json::to_string(&summary).unwrap();
    assert!(!serialized.contains("provider-home"));
    assert!(exchange.next_input().unwrap().is_none());
}

#[test]
fn provider_reply_before_write_ack_never_reconstructs_or_reissues_input() {
    let mut exchange = new_exchange();
    let input = exchange.next_input().unwrap().unwrap();
    reply(&mut exchange, &result(&input).unwrap()).unwrap();
    assert!(exchange.next_input().unwrap().is_none());
    assert!(exchange.summary().is_none());
    exchange
        .input_written(input.sequence(), input.bytes().len())
        .unwrap();
    assert_eq!(exchange.next_input().unwrap().unwrap().sequence(), 1);
    assert!(exchange
        .input_written(input.sequence(), input.bytes().len())
        .is_err());
    assert!(exchange.next_input().is_err());
}

#[test]
fn duplicate_foreign_unsolicited_or_pipelined_frames_stickily_fence_the_exchange() {
    for bytes in [
        b"{\"id\":1,\"id\":1,\"result\":{}}\n".as_slice(),
        b"{\"id\":99,\"result\":{}}\n",
        b"{\"id\":1,\"result\":{},\"error\":{}}\n",
        b"{\"method\":\"item/tool/call\",\"id\":1,\"params\":{}}\n",
        b"{\"method\":\"account/updated\",\"params\":{}}\n",
        b"{\"id\":1,\"result\":{\"codexHome\":\"/fixture/provider-home\",\"platformFamily\":\"unix\",\"platformOs\":\"macos\",\"userAgent\":\"x\",\"userAgent\":\"x\"}}\n",
    ] {
        let mut exchange = new_exchange();let input = exchange.next_input().unwrap().unwrap();
        assert!(exchange.observe_stdout(bytes).is_err());
        assert!(exchange.input_written(input.sequence(), input.bytes().len()).is_err());
        assert!(exchange.next_input().is_err());assert!(exchange.summary().is_none());
    }
    let mut exchange = new_exchange();
    let input = exchange.next_input().unwrap().unwrap();
    let value = result(&input).unwrap();
    reply(&mut exchange, &value).unwrap();
    assert!(reply(&mut exchange, &value).is_err());
}

#[test]
fn residual_routes_controls_or_layers_never_qualify_metadata() {
    for field in [
        "model_provider",
        "forced_login_method",
        "cli_auth_credentials_store",
        "sandbox_mode",
        "approval_policy",
        "web_search",
        "model_providers",
        "mcp_servers",
        "hooks",
        "analytics",
        "features",
        "chatgpt_base_url",
        "openai_base_url",
    ] {
        let mut exchange = before_config();
        let input = exchange.next_input().unwrap().unwrap();
        exchange
            .input_written(input.sequence(), input.bytes().len())
            .unwrap();
        let mut value = configuration();
        value["config"][field] = json!("unexpected");
        assert_eq!(
            reply(&mut exchange, &json!({"id":3,"result":value})),
            Err(MetadataError::Configuration),
            "{field}"
        );
    }
    for feature in recipe::DISABLED_FEATURES {
        let mut value = configuration();
        value["config"]["features"][*feature] = true.into();
        assert_eq!(
            validate_configuration(&value),
            Err(MetadataError::Configuration)
        );
    }
    let mut value = configuration();
    value["layers"] = json!([{"name":"not requested"}]);
    assert_eq!(
        validate_configuration(&value),
        Err(MetadataError::Configuration)
    );
}

#[test]
fn nested_duplicate_configuration_key_is_not_last_value_wins() {
    let mut exchange = before_config();
    let input = exchange.next_input().unwrap().unwrap();
    exchange
        .input_written(input.sequence(), input.bytes().len())
        .unwrap();
    let mut bytes = serde_json::to_string(&json!({"id":3,"result":configuration()})).unwrap();
    bytes = bytes.replace(
        "\"model_provider\":\"openai\"",
        "\"model_provider\":\"other\",\"model_provider\":\"openai\"",
    );
    bytes.push('\n');
    assert_eq!(
        exchange.observe_stdout(bytes.as_bytes()),
        Err(MetadataError::Invalid)
    );
}

#[test]
fn account_drift_at_either_read_never_becomes_signed_out_evidence() {
    for at in [2, 4] {
        let mut exchange = new_exchange();
        for _ in 0..at {
            advance(&mut exchange);
        }
        let input = exchange.next_input().unwrap().unwrap();
        exchange
            .input_written(input.sequence(), input.bytes().len())
            .unwrap();
        let mut value = result(&input).unwrap();
        value["result"]["account"] =
            json!({"type":"chatgpt","email":"fixture@example.test","planType":"pro"});
        assert_eq!(
            reply(&mut exchange, &value),
            Err(MetadataError::UnexpectedAccount)
        );
        assert!(exchange.summary().is_none());
        assert!(exchange.next_input().is_err());
    }
}

#[test]
fn missing_wrong_or_duplicate_write_receipt_cannot_complete_the_exchange() {
    for (sequence, bytes) in [(0, 0), (4, 1), (255, 1)] {
        let mut exchange = new_exchange();
        exchange.next_input().unwrap().unwrap();
        assert!(exchange.input_written(sequence, bytes).is_err());
        assert!(exchange.finish().is_err());
    }
    let mut exchange = new_exchange();
    for _ in 0..4 {
        advance(&mut exchange);
    }
    let input = exchange.next_input().unwrap().unwrap();
    reply(&mut exchange, &result(&input).unwrap()).unwrap();
    assert!(exchange.summary().is_none());
    assert!(exchange.next_input().unwrap().is_none());
    exchange
        .input_written(input.sequence(), input.bytes().len())
        .unwrap();
    assert!(exchange.summary().is_some());
}

#[test]
fn oversized_or_truncated_output_and_post_complete_output_fail_closed() {
    let mut exchange = new_exchange();
    exchange.next_input().unwrap().unwrap();
    assert_eq!(
        exchange.observe_stdout(&vec![b'x'; recipe::MAX_LINE_BYTES + 1]),
        Err(MetadataError::OutputLimit)
    );
    assert!(exchange.next_input().is_err());
    let mut exchange = new_exchange();
    exchange.next_input().unwrap().unwrap();
    exchange.observe_stdout(b"{\"id\":1").unwrap();
    assert_eq!(exchange.finish(), Err(MetadataError::Incomplete));
    let mut exchange = new_exchange();
    for _ in 0..5 {
        advance(&mut exchange);
    }
    assert!(exchange.summary().is_some());
    exchange.observe_stdout(b"{").unwrap();
    assert!(exchange.summary().is_none());
    assert_eq!(exchange.finish(), Err(MetadataError::Incomplete));
}
