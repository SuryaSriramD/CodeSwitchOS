//! Local-only original-authority tests. Synthetic profile/activation records do
//! not qualify a provider, DNS helper, OS guard or accepting startup producer.
use super::*;
use crate::admission::conversation::egress::NativeEgressGate;
use std::io::Write;
use std::net::TcpStream;

fn claim(fixture: &Fixture) -> ConversationTransmission {
    let permit = fixture.admit().unwrap().permit.unwrap();
    fixture
        .service
        .claim_conversation(
            &fixture.session,
            &fixture.owners(),
            &fixture.request,
            &fixture.account,
            permit,
            &fixture.frame,
        )
        .unwrap()
}
fn activate(
    fixture: &Fixture,
    transmission: &mut ConversationTransmission,
    gate: &mut NativeEgressGate,
) -> Result<()> {
    let profile = fixture
        .service
        .load_conversation_profile(&fixture.session, fixture.request.profile_id)
        .unwrap();
    let measured = codeswitch_providers::qualification::measure_launch_files(
        &profile.runtime.path,
        &profile.runtime.path,
    )
    .unwrap();
    let activation = gate.fixture_activation(measured);
    fixture.service.activate_conversation_egress(
        &fixture.session,
        &fixture.owners(),
        &fixture.request,
        &fixture.account,
        transmission,
        gate,
        activation,
    )
}
fn pump(
    fixture: &Fixture,
    transmission: &mut ConversationTransmission,
    gate: &mut NativeEgressGate,
) -> Result<()> {
    fixture.service.pump_conversation_egress(
        &fixture.session,
        &fixture.owners(),
        &fixture.request,
        &fixture.account,
        transmission,
        gate,
    )
}

#[test]
fn prepared_listener_and_proxy_configuration_do_not_authorize_accept_or_dns() {
    let fixture = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let mut transmission = claim(&fixture);
    let mut gate = NativeEgressGate::prepare().unwrap();
    let proxy = gate.take_launch_proxy_url().unwrap();
    assert!(proxy.ends_with(&format!("@127.0.0.1:{}", gate.port().unwrap())));
    assert!(gate.take_launch_proxy_url().is_err());
    let _client =
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, gate.port().unwrap())).unwrap();
    assert!(pump(&fixture, &mut transmission, &mut gate).is_err());
    assert!(gate.fenced());
    assert_eq!(gate.fixture_observation(), (0, false));
    assert!(activate(&fixture, &mut transmission, &mut gate).is_err());
}

#[test]
fn activation_is_original_and_single_use_even_after_a_lost_reply() {
    let fixture = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let mut transmission = claim(&fixture);
    let mut gate = NativeEgressGate::prepare().unwrap();
    gate.take_launch_proxy_url().unwrap();
    activate(&fixture, &mut transmission, &mut gate).unwrap();
    assert!(activate(&fixture, &mut transmission, &mut gate).is_err());
    let mut replacement = NativeEgressGate::prepare().unwrap();
    replacement.take_launch_proxy_url().unwrap();
    assert!(activate(&fixture, &mut transmission, &mut replacement).is_err());
    drop(transmission);
    assert!(fixture.admit().unwrap().permit.is_none());
    assert_eq!(replacement.fixture_observation(), (0, false));
}

#[test]
fn explicit_disconnect_fences_each_purpose_before_native_accept() {
    for purpose in [
        ConversationPurpose::DirectedTurn,
        ConversationPurpose::Helper,
        ConversationPurpose::Evaluation,
    ] {
        let fixture = Fixture::new(ChargeExposure::SubscriptionOnly, purpose);
        let mut transmission = claim(&fixture);
        let mut gate = NativeEgressGate::prepare().unwrap();
        gate.take_launch_proxy_url().unwrap();
        activate(&fixture, &mut transmission, &mut gate).unwrap();
        let _client =
            TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, gate.port().unwrap())).unwrap();
        fixture.disconnect();
        assert!(pump(&fixture, &mut transmission, &mut gate).is_err());
        assert!(gate.fenced());
        assert_eq!(gate.fixture_observation(), (0, false));
        assert!(gate.poll_cleanup().unwrap());
    }
}

#[test]
fn wrong_connect_credential_cannot_start_dns_and_failure_cannot_retry() {
    let fixture = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let mut transmission = claim(&fixture);
    let mut gate = NativeEgressGate::prepare().unwrap();
    gate.take_launch_proxy_url().unwrap();
    activate(&fixture, &mut transmission, &mut gate).unwrap();
    let mut client =
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, gate.port().unwrap())).unwrap();
    client.write_all(b"CONNECT chatgpt.com:443 HTTP/1.1\r\nHost: chatgpt.com:443\r\nProxy-Authorization: Basic invalid\r\n\r\n").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        if pump(&fixture, &mut transmission, &mut gate).is_err() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "local request was not observed"
        );
        std::thread::yield_now();
    }
    assert!(gate.fenced());
    assert_eq!(gate.fixture_observation(), (1, false));
    assert!(pump(&fixture, &mut transmission, &mut gate).is_err());
    let mut invoked = false;
    assert!(fixture
        .service
        .write_conversation(
            &fixture.session,
            &fixture.owners(),
            &fixture.request,
            &fixture.account,
            &mut transmission,
            |_| {
                invoked = true;
                Ok(1)
            }
        )
        .is_err());
    assert!(
        !invoked,
        "fenced egress must also fence later provider input"
    );
}

#[test]
fn uncertain_original_frame_prevents_all_egress() {
    let fixture = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let mut transmission = claim(&fixture);
    let mut gate = NativeEgressGate::prepare().unwrap();
    gate.take_launch_proxy_url().unwrap();
    activate(&fixture, &mut transmission, &mut gate).unwrap();
    let result = fixture
        .service
        .write_conversation(
            &fixture.session,
            &fixture.owners(),
            &fixture.request,
            &fixture.account,
            &mut transmission,
            |_| Err(std::io::Error::other("ambiguous first write")),
        )
        .unwrap();
    assert!(result.is_err());
    assert!(pump(&fixture, &mut transmission, &mut gate).is_err());
    assert_eq!(gate.fixture_observation(), (0, false));
}

#[test]
fn dropping_original_gate_revokes_provider_input_without_another_pump() {
    let fixture = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let mut transmission = claim(&fixture);
    let mut gate = NativeEgressGate::prepare().unwrap();
    gate.take_launch_proxy_url().unwrap();
    activate(&fixture, &mut transmission, &mut gate).unwrap();
    drop(gate);
    let mut invoked = false;
    assert!(fixture
        .service
        .write_conversation(
            &fixture.session,
            &fixture.owners(),
            &fixture.request,
            &fixture.account,
            &mut transmission,
            |_| {
                invoked = true;
                Ok(1)
            }
        )
        .is_err());
    assert!(!invoked);
    let mut replacement = NativeEgressGate::prepare().unwrap();
    replacement.take_launch_proxy_url().unwrap();
    assert!(activate(&fixture, &mut transmission, &mut replacement).is_err());
}
