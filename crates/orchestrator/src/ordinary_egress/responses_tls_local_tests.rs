//! Actual sockets/certificate verifier/record fragmentation. These fixtures
//! qualify only local transport behavior, never a provider or spending permit.
use super::*;
use std::{
    thread,
    time::{Duration, Instant},
};

fn response(body: &[u8], declared: usize) -> Vec<u8> {
    let mut bytes = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {declared}\r\n\r\n"
    )
    .into_bytes();
    bytes.extend_from_slice(body);
    bytes
}
fn exchange(clean: bool, declared_extra: usize) -> (Tls, Result<Zeroizing<Vec<u8>>>) {
    let (mut client, mut server) = fixtures::connected();
    let request = b"POST /disposable-local-fixture HTTP/1.1\r\nContent-Length: 0\r\n\r\n";
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut request_offset = 0;
    let mut sent = false;
    let body = vec![b'x'; CHUNK + 113];
    let mut received = Zeroizing::new(Vec::new());
    loop {
        if request_offset < request.len() {
            request_offset += client.queue(&request[request_offset..]).unwrap();
        }
        assert!(client.write().unwrap() <= CHUNK);
        server.step();
        if !sent && server.received() == request {
            server.respond(&response(&body, body.len() + declared_extra), clean);
            sent = true;
        }
        if let Err(error) = client.read() {
            return (client, Err(error));
        }
        loop {
            match client.plaintext() {
                Ok(Some(bytes)) => {
                    assert!(received.len() + bytes.len() <= http::RESPONSE_LIMIT);
                    received.extend_from_slice(&bytes);
                }
                Ok(None) => break,
                Err(error) => return (client, Err(error)),
            }
        }
        if client.complete() {
            assert!(sent);
            assert_eq!(server.received(), request);
            let result = http::response(&received, client.complete());
            return (client, result);
        }
        assert!(
            Instant::now() < deadline,
            "local TLS exchange exceeded its fixed deadline"
        );
        thread::yield_now();
    }
}
#[test]
fn genuine_fragmented_tls_checks_certificate_name_and_clean_response() {
    let (client, response) = exchange(true, 0);
    assert!(client.complete());
    let response = response.unwrap();
    assert!(response.ends_with(&[b'x'; CHUNK + 113]));
}
#[test]
fn wrong_name_and_unknown_ca_refuse_before_application_plaintext() {
    for (trusted, name) in [(true, "wrong.invalid"), (false, "localhost")] {
        let (mut client, mut server) = fixtures::pair(trusted, name);
        assert!(client.queue(b"must-not-send").is_err());
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(client.write().unwrap() <= CHUNK);
            server.step();
            if client.read().is_err() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "certificate rejection exceeded its fixed deadline"
            );
            thread::yield_now();
        }
        assert!(!client.handshake_complete());
        assert!(client.queue(b"must-not-send").is_err());
        assert!(server.received().is_empty());
        assert!(!client.complete());
    }
}
#[test]
fn complete_http_bytes_without_close_notify_are_not_success() {
    let (client, result) = exchange(false, 0);
    assert!(result.is_err());
    assert!(!client.complete());
}
#[test]
fn authenticated_tls_close_does_not_hide_truncated_http_body() {
    let (client, result) = exchange(true, 1);
    assert!(client.complete());
    assert!(result.is_err());
}
#[test]
fn changed_actual_socket_cannot_adopt_the_original_tls_connection() {
    let (mut original, _server) = fixtures::connected();
    let (replacement, _replacement_server) = fixtures::connected();
    original.socket = replacement.socket;
    assert!(original.read().is_err());
    assert!(original.write().is_err());
    assert!(!original.complete());
}
