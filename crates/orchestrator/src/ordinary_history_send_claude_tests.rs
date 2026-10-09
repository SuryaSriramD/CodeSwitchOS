//! Real original Store/writer/run/Fresh + real local Claude protocol process.
//! The inherited profile is a synthetic cfg(test) fact. It intentionally does
//! NOT overcome unavailable actual same-process account/containment evidence.
use super::*;

pub(super) fn specification(root: &Path, fault: &str) -> CommandSpec {
    let script = root.join("local-claude-startup.py");
    std::fs::write(&script, r#"
import json, os, sys
fault = sys.argv[1]
for line in sys.stdin.buffer:
 request = json.loads(line)
 with open('claude-input-observed.jsonl','ab') as observed: observed.write(line)
 if request['type'] != 'control_request': raise Exception('inference reached metadata-only fixture')
 method = request['request']['subtype']
 if method == 'initialize':
  value = {'pid':os.getpid() + (1 if fault == 'pid' else 0), 'account':{'apiProvider':'firstParty','email':'fixture@example.test','organization':'Display name, not exact orgId','subscriptionType':'pro'}}
 elif method == 'get_settings':
  value = {'effective':{},'sources':[],'applied':{}}
  if fault == 'config': value['effective']['apiKeyHelper'] = 'unsupported'
 else: raise Exception('unexpected metadata operation')
 response = {'type':'control_response','response':{'request_id':request['request_id'],'subtype':'success','response':value}}
 os.write(1,json.dumps(response).encode()+b'\n')
"#).unwrap();
    CommandSpec {
        program: Path::new("/usr/bin/python3").canonicalize().unwrap(),
        args: vec!["-u".into(), script.into_os_string(), fault.into()],
        cwd: root.to_path_buf(),
        environment: BTreeMap::new(),
        max_output_bytes: 1024 * 1024,
    }
}
fn fixture(fault: &str) -> Fixture {
    Fixture::with_provider(
        ChargeExposure::SubscriptionOnly,
        fault,
        "Exact original Claude input must not be sent",
        ProviderKind::Claude,
    )
}
fn observe_refusal(f: &mut Fixture) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match f.advance() {
            Err(error) => return error.to_string(),
            Ok(progress) => assert_eq!(progress, OrdinaryStartupProgress::Metadata),
        }
        assert!(
            Instant::now() < deadline,
            "local Claude bootstrap did not settle"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
fn assert_only_metadata(f: &Fixture, expected: usize) {
    let path = f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .prepared
        .spec
        .cwd
        .join("claude-input-observed.jsonl");
    let bytes = std::fs::read(path).unwrap();
    let lines: Vec<_> = bytes
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(lines.len(), expected);
    for line in lines {
        let v: serde_json::Value = serde_json::from_slice(line).unwrap();
        assert_eq!(v["type"], "control_request");
        assert!(matches!(
            v["request"]["subtype"].as_str(),
            Some("initialize" | "get_settings")
        ));
    }
}
#[test]
fn claude_exact_account_refusal_retains_stage5_fresh_process_and_original_owners() {
    let mut f = fixture("none");
    let error = observe_refusal(&mut f);
    assert!(error.contains("exact organization ID"), "{error}");
    assert_eq!(f.owner.journal_revision, 5);
    let startup = f.owner.startup.as_ref().unwrap();
    assert_eq!(startup.progress, OrdinaryStartupProgress::RecoveryRequired);
    assert!(
        startup.process.is_some()
            && startup.initial_frame.is_none()
            && startup.transmission.is_none()
    );
    assert!(startup.prepared.input.is_some() && f.owner.fresh.is_some());
    let original = startup.process_identity.as_ref().unwrap().clone();
    assert!(matches!(
        startup.process.as_ref().unwrap().bootstrap_observation(),
        Some(BootstrapObservation::ClaudeExactAccountUnavailable { .. })
    ));
    for _ in 0..2 {
        assert!(f.advance().is_err() && f.admit().is_err() && f.write().is_err());
    }
    assert!(f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .process_identity
        .as_ref()
        .unwrap()
        .same_original(&original));
    assert_only_metadata(&f, 2);
    f.assert_held();
}
#[test]
fn claude_pid_or_credential_route_drift_fails_without_consuming_fresh_or_relaunching() {
    for fault in ["pid", "config"] {
        let mut f = fixture(fault);
        observe_refusal(&mut f);
        assert_eq!(f.owner.journal_revision, 5);
        assert!(f.owner.fresh.is_some());
        let startup = f.owner.startup.as_ref().unwrap();
        assert!(startup
            .process
            .as_ref()
            .unwrap()
            .bootstrap_observation()
            .is_none());
        assert!(startup.initial_frame.is_none() && startup.transmission.is_none());
        assert!(f.advance().is_err() && f.admit().is_err());
        assert_only_metadata(&f, if fault == "pid" { 1 } else { 2 });
        f.assert_held();
    }
}
#[test]
fn claude_original_stop_before_spawn_and_after_core_revocation_retains_fresh_and_writer() {
    for spawned in [false, true] {
        let mut f = fixture("none");
        if spawned {
            assert_eq!(f.advance().unwrap(), OrdinaryStartupProgress::Metadata);
        }
        let original = f
            .owner
            .startup
            .as_ref()
            .unwrap()
            .process
            .as_ref()
            .map(|process| process.identity());
        f.owner.control.request_stop();
        let revision = f.owner.journal_revision;
        let _new_core = f.service.begin_execution_lifecycle().unwrap();
        f.service
            .stop_ordinary_history_startup(&mut f.owner)
            .unwrap();
        f.service
            .stop_ordinary_history_startup(&mut f.owner)
            .unwrap();
        assert!(f.advance().is_err() && f.admit().is_err() && f.write().is_err());
        assert_eq!(f.owner.journal_revision, revision);
        let startup = f.owner.startup.as_ref().unwrap();
        assert_eq!(startup.process.is_some(), spawned);
        assert!(startup.shutdown_attempted);
        assert_eq!(startup.progress, OrdinaryStartupProgress::RecoveryRequired);
        assert_eq!(startup.shutdown.is_some(), spawned);
        // Cleanup borrows the original process: neither a successful drain nor
        // an uncertain result can discard it or create replacement custody.
        if let Some(original) = original {
            assert!(original.same_original(&startup.process.as_ref().unwrap().identity()));
            assert!(original.same_original(startup.process_identity.as_ref().unwrap()));
        } else {
            assert!(startup.process_identity.is_none());
        }
        assert!(f.owner.fresh.is_some() && f.owner.writer.is_some() && f.owner.run.is_some());
    }
}
#[test]
fn claude_changed_bound_session_is_rejected_before_durable_startup_or_spawn() {
    let mut f = fixture("none");
    let startup = f.owner.startup.as_mut().unwrap();
    let position = startup
        .prepared
        .spec
        .args
        .iter()
        .position(|v| v == "--session-id")
        .unwrap();
    startup.prepared.spec.args[position + 1] = Uuid::new_v4().to_string().into();
    assert!(f.advance().is_err());
    assert_eq!(f.owner.journal_revision, 4);
    assert!(f.owner.startup.as_ref().unwrap().process.is_none());
    assert!(f.owner.fresh.is_some());
    f.assert_held();
}
