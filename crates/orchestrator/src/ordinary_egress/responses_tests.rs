//! Pure framing and genuine local-resource checks. No provider credentials,
//! provider DNS/TLS requests, qualification or activation are manufactured.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
const TOKEN: &str = "disposable-test-bearer";
fn body() -> Vec<u8> {
    br#"{"model":"fixture-model","stream":true,"store":false,"input":[{"role":"user","content":"exact input"}],"tools":[{"type":"function","name":"coordinator_read","parameters":{"type":"object"}}]}"#.to_vec()
}
fn binding(body: &[u8]) -> http::RequestBinding {
    http::RequestBinding {
        bearer_sha256: Sha256::digest(TOKEN).into(),
        body_sha256: Sha256::digest(body).into(),
        account: Zeroizing::new("fixture-account".into()),
        model: "fixture-model".into(),
        tools: BTreeSet::from(["coordinator_read".into()]),
    }
}
fn local_request(credential: &http::Credential, body: &[u8], extra: &str) -> Vec<u8> {
    let base = credential.base(4321);
    let path = base.strip_prefix("http://127.0.0.1:4321").unwrap();
    let mut bytes = format!("POST {path}/responses HTTP/1.1\r\nHost: 127.0.0.1:4321\r\nAuthorization: Bearer {TOKEN}\r\nChatGPT-Account-Id: fixture-account\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}\r\n", body.len()).into_bytes();
    bytes.extend_from_slice(body);
    bytes
}
#[test]
fn fragmented_exact_request_is_rebuilt_without_local_secret_or_metadata() {
    let credential = http::Credential::fresh();
    let body = body();
    let binding = binding(&body);
    let input = local_request(
        &credential,
        &body,
        "Session_Id: private-local-session\r\nAccept-Encoding: gzip\r\n",
    );
    for end in 0..input.len() {
        assert!(http::request(&input[..end], 4321, &credential, &binding)
            .unwrap()
            .is_none());
    }
    let output = http::request(&input, 4321, &credential, &binding)
        .unwrap()
        .unwrap();
    let text = std::str::from_utf8(&output).unwrap();
    assert!(text.starts_with("POST /backend-api/codex/responses HTTP/1.1\r\nHost: chatgpt.com\r\n"));
    assert!(text.contains("Accept-Encoding: identity\r\nConnection: close\r\n"));
    assert!(output.ends_with(&body));
    assert!(
        !text.contains("/codeswitch/")
            && !text.contains("private-local-session")
            && !text.contains("gzip")
    );
}
#[test]
fn wrong_client_credential_account_original_body_and_route_refuse() {
    let credential = http::Credential::fresh();
    let body = body();
    let binding = binding(&body);
    let original = String::from_utf8(local_request(&credential, &body, "")).unwrap();
    for changed in [
        original.replace(TOKEN, "changed"),
        original.replace("fixture-account", "other-account"),
        original.replace("exact input", "other input"),
        original.replace("/responses HTTP", "/responses?path=other HTTP"),
        original.replace("POST ", "GET "),
        original.replace("127.0.0.1:4321", "127.0.0.1:4322"),
    ] {
        assert!(http::request(changed.as_bytes(), 4321, &credential, &binding).is_err());
    }
    let foreign = http::Credential::fresh();
    assert!(http::request(original.as_bytes(), 4321, &foreign, &binding).is_err());
}
#[test]
fn duplicate_keys_native_tools_and_changed_model_are_refused_even_with_matching_digest() {
    let credential = http::Credential::fresh();
    for body in [
        br#"{"model":"fixture-model","model":"fixture-model","stream":true,"store":false,"tools":[]}"#.as_slice(),
        br#"{"model":"other-model","stream":true,"store":false,"tools":[{"type":"function","name":"coordinator_read"}]}"#,
        br#"{"model":"fixture-model","stream":true,"store":false,"tools":[{"type":"web_search"}]}"#,
        br#"{"model":"fixture-model","stream":true,"store":false,"tools":[{"type":"function","name":"coordinator_read","parameters":{"a":1,"a":2}}]}"#,
        br#"{"model":"fixture-model","stream":true,"store":false,"previous_response_id":"other","tools":[]}"#,
        br#"{"model":"fixture-model","stream":true,"store":false,"tools":[{"type":"function","name":"coordinator_read"},{"type":"function","name":"coordinator_read"}]}"#,
    ] {
        assert!(http::request(&local_request(&credential, body, ""), 4321, &credential, &binding(body)).is_err());
    }
}
#[test]
fn ambiguous_framing_header_forwarding_pipeline_and_bounds_refuse() {
    let credential = http::Credential::fresh();
    let body = body();
    let binding = binding(&body);
    for header in [
        "Transfer-Encoding: chunked\r\n",
        "Content-Length: 1\r\n",
        "HOST: attacker\r\n",
        "Cookie: private\r\n",
        "X-Forwarded-Host: attacker\r\n",
        " Expect: 100-continue\r\n",
    ] {
        assert!(http::request(
            &local_request(&credential, &body, header),
            4321,
            &credential,
            &binding
        )
        .is_err());
    }
    let mut pipelined = local_request(&credential, &body, "");
    pipelined.extend_from_slice(b"POST /extra HTTP/1.1\r\n\r\n");
    assert!(http::request(&pipelined, 4321, &credential, &binding).is_err());
    assert!(http::request(&vec![b'x'; 16 * 1024 + 1], 4321, &credential, &binding).is_err());
    assert!(http::request(
        &vec![b'x'; http::REQUEST_LIMIT + 16 * 1024 + 1],
        4321,
        &credential,
        &binding
    )
    .is_err());
}
fn response(headers: &str, body: &[u8]) -> Vec<u8> {
    let mut result =
        format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{headers}\r\n").into_bytes();
    result.extend_from_slice(body);
    result
}
#[test]
fn complete_response_decodes_chunks_without_forwarding_extra_headers() {
    let raw = response(
        "Transfer-Encoding: chunked\r\nSet-Cookie: discarded\r\n",
        b"4\r\ndata\r\n2\r\n\n\n\r\n0\r\n\r\n",
    );
    let output = http::response(&raw, true).unwrap();
    assert!(output.ends_with(b"data\n\n"));
    assert!(std::str::from_utf8(&output)
        .unwrap()
        .contains("Content-Length: 6\r\n"));
    assert!(!std::str::from_utf8(&output).unwrap().contains("Set-Cookie"));
    assert!(http::response(&raw, false).is_err());
}
#[test]
fn redirect_unclean_close_truncated_or_ambiguous_response_never_returns_partial_success() {
    for raw in [
        response("Content-Length: 4\r\n", b"abc"),
        response("Content-Length: 4\r\n", b"abcde"),
        response(
            "Content-Length: 4\r\nTransfer-Encoding: chunked\r\n",
            b"data",
        ),
        response("Location: https://other.invalid\r\n", b"data"),
        response("Content-Encoding: gzip\r\n", b"data"),
        response("Transfer-Encoding: chunked\r\n", b"4\r\ndata\r\n"),
        response(
            "Transfer-Encoding: chunked\r\n",
            b"4;x=1\r\ndata\r\n0\r\n\r\n",
        ),
        response(
            "Transfer-Encoding: chunked\r\n",
            b"0\r\nTrailer: changed\r\n\r\n",
        ),
        b"HTTP/1.1 302 Found\r\nContent-Type: text/event-stream\r\n\r\n".to_vec(),
    ] {
        assert!(http::response(&raw, true).is_err());
    }
    assert!(http::response(&response("Content-Length: 4\r\n", b"data"), false).is_err());
    assert!(http::response(&vec![0; http::RESPONSE_LIMIT + 16 * 1024 + 1], true).is_err());
}
#[test]
fn original_local_listener_configuration_is_single_use_and_inert() {
    let mut gate = NativeResponsesGate::prepare().unwrap();
    let config = gate.take_configuration().unwrap();
    assert!(config.contains(&format!(
        "http://127.0.0.1:{}/codeswitch/",
        gate.port().unwrap()
    )));
    assert!(gate.take_configuration().is_err());
    let _client =
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, gate.port().unwrap())).unwrap();
    assert!(!gate.armed() && !gate.complete());
    assert!(gate.downstream.is_none() && gate.resolver.is_none() && gate.tls.is_none());
    gate.revoke();
    assert!(gate.poll_cleanup().unwrap());
    assert!(gate.fenced && gate.downstream.is_none());
    assert!(gate.take_configuration().is_err());
}
