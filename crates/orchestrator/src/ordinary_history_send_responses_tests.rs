//! Real original Send/writer/run/process and admission fixture; gateway
//! qualification is synthetic and local clients send only refused input.
//! There is no DNS, provider request or production activation in this suite.
use super::*;
use crate::admission::conversation::egress::responses::{NativeResponsesGate, ResponsesActivation};
use std::{io::Write, net::TcpStream};
fn activation(f: &Fixture, gate: &NativeResponsesGate) -> ResponsesActivation {
    let startup = f.owner.startup.as_ref().unwrap();
    let process = startup.process.as_ref().unwrap();
    let measurement = codeswitch_providers::qualification::measure_launch_files(
        &startup.prepared.spec.program,
        &startup.prepared.spec.program,
    )
    .unwrap();
    gate.fixture_activation(
        process,
        f.owner.cancellation_control(),
        startup.prepared.profile.account().into(),
        measurement,
        b"unused refused local fixture",
    )
}
fn activate(
    f: &mut Fixture,
    gate: &mut NativeResponsesGate,
    activation: ResponsesActivation,
) -> Result<()> {
    let startup = f.owner.startup.as_mut().unwrap();
    f.service.activate_conversation_responses(
        &f.session,
        &ConversationOwners {
            writer: f.owner.writer.as_ref().unwrap(),
            run: f.owner.run.as_ref().unwrap(),
        },
        &startup.prepared.request,
        startup.prepared.profile.account(),
        startup.transmission.as_mut().unwrap(),
        startup.process.as_ref().unwrap(),
        gate,
        activation,
    )
}
fn pump(f: &mut Fixture, gate: &mut NativeResponsesGate) -> Result<()> {
    let startup = f.owner.startup.as_mut().unwrap();
    f.service.pump_conversation_responses(
        &f.session,
        &ConversationOwners {
            writer: f.owner.writer.as_ref().unwrap(),
            run: f.owner.run.as_ref().unwrap(),
        },
        &startup.prepared.request,
        startup.prepared.profile.account(),
        startup.transmission.as_mut().unwrap(),
        startup.process.as_mut().unwrap(),
        gate,
    )
}
fn sent() -> Fixture {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    f.ready();
    assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
    assert_eq!(f.write().unwrap(), OrdinaryStartupProgress::InputSent);
    f
}
#[test]
fn responses_gate_lost_activation_reply_cannot_rearm_or_replace_original() {
    let mut f = sent();
    let mut gate = NativeResponsesGate::prepare().unwrap();
    gate.take_configuration().unwrap();
    let original = activation(&f, &gate);
    activate(&mut f, &mut gate, original).unwrap();
    let retry = activation(&f, &gate);
    assert!(activate(&mut f, &mut gate, retry).is_err());
    let mut replacement = NativeResponsesGate::prepare().unwrap();
    replacement.take_configuration().unwrap();
    let changed = activation(&f, &replacement);
    assert!(activate(&mut f, &mut replacement, changed).is_err());
    assert_eq!(replacement.fixture_observation(), (false, false, false));
    assert!(f.owner.fresh.is_none());
    f.assert_held();
}
#[test]
fn responses_gate_foreign_local_client_cannot_start_dns_or_retry() {
    let mut f = sent();
    let mut gate = NativeResponsesGate::prepare().unwrap();
    gate.take_configuration().unwrap();
    let original = activation(&f, &gate);
    activate(&mut f, &mut gate, original).unwrap();
    let mut client =
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, gate.port().unwrap())).unwrap();
    client
        .write_all(b"POST /wrong/responses HTTP/1.1\r\nHost: wrong\r\nContent-Length: 0\r\n\r\n")
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    while pump(&mut f, &mut gate).is_ok() {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert_eq!(gate.fixture_observation(), (false, false, true));
    assert!(pump(&mut f, &mut gate).is_err());
    f.assert_held();
}
#[test]
fn responses_gate_original_stop_or_disconnect_refuses_before_accept() {
    for stop in [true, false] {
        let mut f = sent();
        let mut gate = NativeResponsesGate::prepare().unwrap();
        gate.take_configuration().unwrap();
        let original = activation(&f, &gate);
        activate(&mut f, &mut gate, original).unwrap();
        let _client =
            TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, gate.port().unwrap())).unwrap();
        if stop {
            f.owner.cancellation_control().request_stop();
        } else {
            f.disconnect();
        }
        assert!(pump(&mut f, &mut gate).is_err());
        assert_eq!(gate.fixture_observation(), (false, false, true));
        f.assert_held();
    }
}
#[test]
fn responses_gate_foreign_process_and_control_cannot_adopt_original_transmission() {
    let mut f = sent();
    let foreign = sent();
    let mut gate = NativeResponsesGate::prepare().unwrap();
    gate.take_configuration().unwrap();
    let changed = activation(&foreign, &gate);
    assert!(activate(&mut f, &mut gate, changed).is_err());
    assert_eq!(gate.fixture_observation(), (false, false, false));
    let original = activation(&f, &gate);
    activate(&mut f, &mut gate, original).unwrap();
    f.assert_held();
}

#[test]
fn original_stop_closes_retained_local_tls_and_foreign_control_cannot_substitute() {
    let mut f = sent();
    let foreign = sent();
    let mut gate = NativeResponsesGate::prepare().unwrap();
    gate.take_configuration().unwrap();
    let original = activation(&f, &gate);
    activate(&mut f, &mut gate, original).unwrap();
    let peer = gate.fixture_attach_connected_tls();
    assert!(!peer.client_closed());

    foreign.owner.cancellation_control().request_stop();
    pump(&mut f, &mut gate).unwrap();
    assert!(!peer.client_closed());
    assert!(!f.owner.cancellation_control().requested());

    f.owner.cancellation_control().request_stop();
    assert!(pump(&mut f, &mut gate).is_err());
    let deadline = Instant::now() + Duration::from_secs(1);
    while !peer.client_closed() {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert!(!gate.complete());
    assert!(gate.poll_cleanup().unwrap());
    assert!(pump(&mut f, &mut gate).is_err());
    let retry = activation(&f, &gate);
    assert!(activate(&mut f, &mut gate, retry).is_err());
    f.assert_held();
}

#[test]
fn responses_input_requires_same_original_activation_before_first_cli_slice() {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    f.ready();
    assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
    let mut gateway = NativeResponsesGate::prepare().unwrap();
    gateway.take_configuration().unwrap();
    let check = |f: &Fixture, gateway: &NativeResponsesGate| {
        let startup = f.owner.startup.as_ref().unwrap();
        gateway.require_first_input(
            startup.transmission.as_ref().unwrap(),
            startup.process.as_ref().unwrap(),
            &f.owner.cancellation_control(),
        )
    };
    assert!(check(&f, &gateway).is_err());
    assert!(!f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .process
        .as_ref()
        .unwrap()
        .first_input_complete());
    let original = activation(&f, &gateway);
    activate(&mut f, &mut gateway, original).unwrap();
    check(&f, &gateway).unwrap();
    check(&f, &gateway).unwrap(); // Readiness does not consume or recreate input.
    assert!(!f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .process
        .as_ref()
        .unwrap()
        .first_input_complete());
    let other = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    let startup = f.owner.startup.as_ref().unwrap();
    assert!(gateway
        .require_first_input(
            startup.transmission.as_ref().unwrap(),
            startup.process.as_ref().unwrap(),
            &other.owner.cancellation_control()
        )
        .is_err());
    f.owner.cancellation_control().request_stop();
    assert!(check(&f, &gateway).is_err());
    assert_eq!(gateway.fixture_observation(), (false, false, false));
    f.assert_held();
}

#[test]
fn responses_input_revocation_or_replaced_transmission_cannot_reuse_armed_listener() {
    for revoke in [false, true] {
        let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
        f.ready();
        assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
        let mut gateway = NativeResponsesGate::prepare().unwrap();
        gateway.take_configuration().unwrap();
        let original = activation(&f, &gateway);
        activate(&mut f, &mut gateway, original).unwrap();
        let mut foreign = None;
        if revoke {
            gateway.revoke();
        } else {
            let mut other = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
            other.ready();
            assert_eq!(other.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
            foreign = Some(other);
        }
        let startup = f.owner.startup.as_ref().unwrap();
        let transmission =
            foreign
                .as_ref()
                .map_or(startup.transmission.as_ref().unwrap(), |other| {
                    other
                        .owner
                        .startup
                        .as_ref()
                        .unwrap()
                        .transmission
                        .as_ref()
                        .unwrap()
                });
        assert!(gateway
            .require_first_input(
                transmission,
                startup.process.as_ref().unwrap(),
                &f.owner.cancellation_control()
            )
            .is_err());
        assert!(!startup.process.as_ref().unwrap().first_input_complete());
        assert!(!gateway.fixture_observation().0 && !gateway.fixture_observation().1);
        f.assert_held();
    }
}
