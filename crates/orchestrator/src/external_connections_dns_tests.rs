//! These fixtures use the real retained watchdog with a fixed local reply child.
//! They neither execute the DNS helper mode nor qualify network transport.
use super::*;
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

fn helper() -> MeasuredExecutable {
    let path = std::env::var_os("CODESWITCH_RUNNER_TEST_HELPER")
        .map(PathBuf::from)
        .expect("native wrapper must prepare CODESWITCH_RUNNER_TEST_HELPER")
        .canonicalize()
        .unwrap();
    codeswitch_providers::qualification::measure_runtime_file(&path)
        .unwrap()
        .runtime()
        .clone()
}
fn binding() -> Binding {
    Binding {
        core: Uuid::new_v4(),
        generation: 1,
        project: Uuid::new_v4(),
        session: Uuid::new_v4(),
        setup: Uuid::new_v4(),
        approval: Uuid::new_v4(),
        configuration: "a".repeat(64),
        consent: "b".repeat(64),
        helper: helper(),
        endpoint: ExternalDnsEndpoint::Mcp,
    }
}
fn payload(challenge: Uuid) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(&external_dns::Reply {
        version: 1,
        challenge,
        endpoint: ExternalDnsEndpoint::Mcp,
        addresses: vec!["1.1.1.1".parse().unwrap()],
    })
    .unwrap();
    bytes.push(b'\n');
    bytes
}
fn script(bytes: &[u8], tail: &str) -> String {
    // The JSON literal contains only an encoded byte string; no shell is used.
    format!(
        "#!/usr/bin/python3\nimport base64,sys,time\nsys.stdout.buffer.write(base64.b64decode({}))\nsys.stdout.buffer.flush()\n{tail}\n",
        serde_json::to_string(&base64::engine::general_purpose::STANDARD.encode(bytes)).unwrap()
    )
}
fn child(resolver: &mut Resolver, script: &str) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("fixed-local-dns-reply");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Only cfg(test) can substitute this child. The outer native watchdog stays
    // exactly measured; the v11 identity/argv/policy/held root remain unchanged.
    resolver.launch.as_mut().unwrap().command.program = path;
    resolver.launch.as_ref().unwrap().validate().unwrap();
    directory
}
fn fixture(script: &str, challenge: Uuid) -> (tempfile::TempDir, Resolver) {
    let binding = binding();
    let launch = binding.launch(challenge).unwrap();
    let mut resolver = Resolver {
        binding,
        challenge,
        directory: File::open("/").unwrap(),
        launch: Some(launch),
        client: None,
        claimed: false,
        cancelled: false,
        terminal: false,
        deadline: None,
    };
    let directory = child(&mut resolver, script);
    (directory, resolver)
}
fn finish(resolver: &mut Resolver) -> Result<ResolvedEndpoint> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(endpoint) = resolver.advance()? {
            return Ok(endpoint);
        }
        assert!(
            Instant::now() < deadline,
            "original resolver did not settle"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn cleanup(resolver: &mut Resolver) {
    resolver.cancel();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !resolver.cleanup().unwrap() {
        assert!(
            Instant::now() < deadline,
            "original child remains unresolved"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn fixed_local_watchdog_requires_original_terminal_and_cannot_start_or_return_twice() {
    let challenge = Uuid::new_v4();
    let (_directory, mut owner) = fixture(&script(&payload(challenge), "sys.exit(0)"), challenge);
    owner.start().unwrap();
    assert!(owner.start().is_err());
    let endpoint = finish(&mut owner).unwrap();
    assert_eq!(endpoint.peer, "1.1.1.1:443".parse().unwrap());
    assert_eq!(endpoint.challenge, challenge);
    assert!(endpoint.binding == owner.binding);
    assert!(owner.advance().is_err());
    cleanup(&mut owner);
    assert!(owner.advance().is_err());
}
#[test]
fn valid_bytes_with_failed_exit_mismatched_challenge_or_truncated_body_never_pin() {
    for mode in 0..4 {
        let challenge = Uuid::new_v4();
        let script = match mode {
            0 => script(&payload(challenge), "sys.exit(7)"),
            1 => script(&payload(Uuid::new_v4()), "sys.exit(0)"),
            2 => script(b"{", "sys.exit(0)"),
            _ => script(&payload(challenge), "sys.stderr.write('fixture error')"),
        };
        let (_directory, mut owner) = fixture(&script, challenge);
        assert!(finish(&mut owner).is_err());
        assert!(owner.claimed);
        assert!(owner.start().is_err());
        cleanup(&mut owner);
    }
}
#[test]
fn cancelled_original_never_pins_early_bytes_and_retains_actual_cleanup() {
    let challenge = Uuid::new_v4();
    let marker_directory = tempfile::tempdir().unwrap();
    let marker = marker_directory.path().join("reply-flushed");
    let tail = format!(
        "open({}, 'wb').close()\ntime.sleep(30)",
        serde_json::to_string(marker.to_str().unwrap()).unwrap()
    );
    let (_directory, mut owner) = fixture(&script(&payload(challenge), &tail), challenge);
    owner.start().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !marker.exists() {
        // Keep pumping the actual watchdog while the fixed local child emits
        // its valid reply. Bytes alone must never become a positive endpoint.
        assert!(owner.advance().unwrap().is_none());
        assert!(Instant::now() < deadline, "fixed reply did not flush");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!owner.terminal);
    owner.cancel();
    assert!(owner.advance().is_err());
    assert!(owner.start().is_err());
    assert!(owner.client.is_some());
    cleanup(&mut owner);
    assert!(owner.terminal);
    assert!(owner.advance().is_err());
}
#[test]
fn changed_measured_helper_spends_original_before_launch_without_a_replacement_child() {
    use std::io::Write;

    let challenge = Uuid::new_v4();
    let (directory, mut owner) = fixture(&script(&payload(challenge), "sys.exit(0)"), challenge);
    let copied = directory.path().join("measured-watchdog");
    std::fs::copy(&owner.binding.helper.path, &copied).unwrap();
    std::fs::set_permissions(&copied, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Measurement deliberately rejects aliases such as macOS /var -> /private/var.
    // Retain this exact copied file's canonical path before measuring its bytes.
    let copied = copied.canonicalize().unwrap();
    owner.binding.helper = codeswitch_providers::qualification::measure_runtime_file(&copied)
        .unwrap()
        .runtime()
        .clone();
    // The actual measured native helper changes after allocation. Its bytes
    // must be rejected before RunnerClient can launch the fixed local child.
    std::fs::OpenOptions::new()
        .append(true)
        .open(&copied)
        .unwrap()
        .write_all(b"changed-after-native-measurement")
        .unwrap();
    assert!(owner.start().is_err());
    assert!(owner.claimed);
    assert!(owner.launch.is_none());
    assert!(owner.client.is_none());
    assert!(owner.advance().is_err());
    assert!(owner.start().is_err());
    owner.cancel();
    // A spent launch with no retained client remains conservative; this test
    // does not convert pre-launch failure into release or retry authority.
    assert!(!owner.cleanup().unwrap());
    assert!(owner.client.is_none());
}
#[test]
fn early_valid_bytes_cannot_extend_original_three_second_deadline_or_replace_cleanup() {
    let challenge = Uuid::new_v4();
    let marker_directory = tempfile::tempdir().unwrap();
    let marker = marker_directory.path().join("reply-flushed");
    let tail = format!(
        "open({}, 'wb').close()\ntime.sleep(30)",
        serde_json::to_string(marker.to_str().unwrap()).unwrap()
    );
    let (_directory, mut owner) = fixture(&script(&payload(challenge), &tail), challenge);
    owner.start().unwrap();
    let deadline = owner.deadline.unwrap();
    let original_client = std::ptr::from_ref(owner.client.as_deref().unwrap());
    while !marker.exists() {
        assert!(owner.advance().unwrap().is_none());
        assert!(
            Instant::now() < deadline,
            "fixed original reply did not flush"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!owner.terminal);
    loop {
        if Instant::now() >= deadline {
            assert!(owner.advance().is_err());
            break;
        }
        match owner.advance() {
            Ok(None) => std::thread::sleep(Duration::from_millis(1)),
            Ok(Some(_)) => panic!("early reply qualified before the actual terminal"),
            Err(_) => break,
        }
    }
    assert!(Instant::now() >= deadline);
    assert_eq!(owner.deadline, Some(deadline));
    assert!(owner.cancelled);
    assert!(!owner.terminal);
    assert!(std::ptr::eq(
        owner.client.as_deref().unwrap(),
        original_client
    ));
    assert!(owner.start().is_err());
    assert!(owner.advance().is_err());
    cleanup(&mut owner);
    assert!(owner.terminal);
    assert!(std::ptr::eq(
        owner.client.as_deref().unwrap(),
        original_client
    ));
    assert_eq!(owner.deadline, Some(deadline));
}
#[test]
fn cancelled_unstarted_original_never_launches() {
    let challenge = Uuid::new_v4();
    let (_directory, mut owner) = fixture(&script(&payload(challenge), "sys.exit(0)"), challenge);
    owner.cancel();
    assert!(owner.advance().is_err());
    assert!(owner.start().is_err());
    assert!(!owner.claimed);
    assert!(owner.client.is_none());
    assert!(owner.cleanup().unwrap());
}
#[test]
fn invalid_reply_shape_private_addresses_and_unbounded_reply_refuse() {
    let challenge = Uuid::new_v4();
    let valid = payload(challenge);
    assert!(decode(&valid, challenge, ExternalDnsEndpoint::Mcp).is_ok());
    for replacement in ["127.0.0.1", "10.0.0.1", "::1", "fc00::1"] {
        let mut reply: external_dns::Reply = serde_json::from_slice(&valid).unwrap();
        reply.addresses = vec![replacement.parse().unwrap()];
        let mut bytes = serde_json::to_vec(&reply).unwrap();
        bytes.push(b'\n');
        assert!(decode(&bytes, challenge, ExternalDnsEndpoint::Mcp).is_err());
    }
    for mode in 0..7 {
        let mut value: serde_json::Value = serde_json::from_slice(&valid).unwrap();
        match mode {
            0 => value["version"] = 2.into(),
            1 => value["challenge"] = Uuid::new_v4().to_string().into(),
            2 => value["endpoint"] = serde_json::to_value(ExternalDnsEndpoint::GitHubApi).unwrap(),
            3 => value["addresses"] = serde_json::json!([]),
            4 => value["addresses"] = serde_json::json!(["1.1.1.1", "1.1.1.1"]),
            5 => value["extra"] = true.into(),
            _ => {
                value["addresses"] = serde_json::json!((1..=17)
                    .map(|last| format!("1.1.1.{last}"))
                    .collect::<Vec<_>>())
            }
        }
        let mut bytes = serde_json::to_vec(&value).unwrap();
        bytes.push(b'\n');
        assert!(decode(&bytes, challenge, ExternalDnsEndpoint::Mcp).is_err());
    }
    assert!(decode(
        &valid[..valid.len() - 1],
        challenge,
        ExternalDnsEndpoint::Mcp
    )
    .is_err());
    assert!(decode(&vec![b'\n'; 4097], challenge, ExternalDnsEndpoint::Mcp).is_err());
    let mut unicode = binding();
    unicode.configuration = "é".repeat(32);
    assert!(unicode.launch(challenge).is_err());
}
// Called by the actual local consent fixture. This never installs a beta or
// transport issuer, opens a vault, or uses the production DNS child.
pub(super) fn bound_owner(source: Arc<BrokerSource>) {
    let helper = helper();
    let session = Uuid::new_v4();
    let mut owner = Resolver::mcp(&source, session, &helper).unwrap();
    assert!(owner.matches(&source, session, &helper).is_ok());
    assert!(owner.matches(&source, Uuid::new_v4(), &helper).is_err());
    assert!(Resolver::mcp(&source, Uuid::nil(), &helper).is_err());
    let challenge = owner.challenge;
    let _directory = child(&mut owner, &script(&payload(challenge), "sys.exit(0)"));
    let observed = finish(&mut owner).unwrap();
    assert_eq!(
        observed.mcp_peer(&source, session, &helper).unwrap(),
        "1.1.1.1:443".parse().unwrap()
    );
    assert!(observed.mcp_peer(&source, Uuid::new_v4(), &helper).is_err());
    let mut other_helper = helper.clone();
    other_helper.path = "/different-measured-helper".into();
    assert!(observed.mcp_peer(&source, session, &other_helper).is_err());
    cleanup(&mut owner);
}
