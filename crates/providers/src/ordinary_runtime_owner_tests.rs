use super::*;
use std::{collections::BTreeMap, path::Path, thread, time::Instant};

fn specification(root: &Path) -> CommandSpec {
    CommandSpec {
        program: Path::new("/usr/bin/python3").canonicalize().unwrap(),
        args: vec![
            "-u".into(),
            "-c".into(),
            "import os,sys\nfor line in sys.stdin.buffer:\n os.write(1,line)".into(),
        ],
        cwd: root.canonicalize().unwrap(),
        environment: BTreeMap::new(),
        max_output_bytes: 256 * 1024,
    }
}
fn echo(owner: &mut OrdinaryRuntimeOwner, expected: &[u8]) {
    let end = Instant::now() + Duration::from_secs(3);
    let mut observed = Vec::new();
    while observed.len() < expected.len() {
        assert!(owner.poll().unwrap().is_none());
        for chunk in owner.take_stream_chunks() {
            assert_eq!(chunk.stream, crate::runner::ProcessStream::Stdout);
            observed.extend(chunk.bytes);
        }
        assert!(Instant::now() < end, "original fixture did not echo input");
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(observed, expected);
}
#[test]
fn original_process_accepts_only_its_claimed_frame_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = OrdinaryRuntimeOwner::spawn(&specification(dir.path())).unwrap();
    let original = owner.identity();
    let frame = b"original user frame\n";
    owner.claim_first_input(&original, frame).unwrap();
    assert!(owner.claim_first_input(&original, frame).is_err());
    let written = owner.write_first_slice(&original, frame).unwrap();
    assert_eq!(written, frame.len());
    // Caller reply loss cannot reset either cursor or reopen the legacy path.
    assert!(owner.write_first_slice(&original, frame).is_err());
    assert!(owner.try_write_legacy(frame).is_err());
    assert!(owner.first_input_complete());
    echo(&mut owner, frame);
}
#[test]
fn replacement_process_with_identical_launch_cannot_adopt_original_claim() {
    let dir = tempfile::tempdir().unwrap();
    let spec = specification(dir.path());
    let mut first = OrdinaryRuntimeOwner::spawn(&spec).unwrap();
    let mut replacement = OrdinaryRuntimeOwner::spawn(&spec).unwrap();
    assert_eq!(first.launch_digest(), replacement.launch_digest());
    let original = first.identity();
    first.claim_first_input(&original, b"original\n").unwrap();
    assert!(replacement
        .claim_first_input(&original, b"original\n")
        .is_err());
    assert!(replacement
        .write_first_slice(&original, b"original\n")
        .is_err());
    assert!(first
        .write_first_slice(&replacement.identity(), b"original\n")
        .is_err());
    assert!(!first.first_input_complete());
}
#[test]
fn changed_and_oversized_slices_cannot_send_and_stop_is_irreversible() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = OrdinaryRuntimeOwner::spawn(&specification(dir.path())).unwrap();
    let original = owner.identity();
    owner.claim_first_input(&original, b"original\n").unwrap();
    assert!(owner.write_first_slice(&original, b"changed!\n").is_err());
    assert!(owner
        .write_first_slice(&original, &vec![b'x'; 16 * 1024 + 1])
        .is_err());
    owner.fence_input();
    assert!(owner.write_first_slice(&original, b"original\n").is_err());
    assert!(!owner.first_input_complete());
}
#[test]
fn separately_authorized_legacy_process_cannot_be_promoted_to_admission() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = OrdinaryRuntimeOwner::spawn_legacy(&specification(dir.path())).unwrap();
    let original = owner.identity();
    assert!(owner.measured_runtime().is_none());
    assert!(owner
        .claim_first_input(&original, b"new authority\n")
        .is_err());
    assert_eq!(owner.try_write_legacy(b"legacy\n").unwrap(), 7);
    echo(&mut owner, b"legacy\n");
}
#[test]
fn claimed_owner_drop_never_adopts_an_old_process_identity() {
    let dir = tempfile::tempdir().unwrap();
    let spec = specification(dir.path());
    let original = {
        let mut owner = OrdinaryRuntimeOwner::spawn(&spec).unwrap();
        let original = owner.identity();
        owner.claim_first_input(&original, b"original\n").unwrap();
        original
    };
    let mut replacement = OrdinaryRuntimeOwner::spawn(&spec).unwrap();
    assert!(replacement
        .claim_first_input(&original, b"original\n")
        .is_err());
}

// Local protocol process only. These fixtures exercise real pipe ownership and
// exact metadata correlation; they do not qualify a provider/OS/account route.
fn bootstrap_specification(root: &Path, provider: &str, fault: &str) -> CommandSpec {
    let mut spec = specification(root);
    spec.args = vec!["-u".into(), "-c".into(), r#"
import json, os, sys
provider, fault, home = sys.argv[1:]
for line in sys.stdin.buffer:
 request = json.loads(line)
 if provider == 'codex':
  method = request.get('method')
  if method == 'initialized': continue
  if method == 'initialize':
   result = {'codexHome':home, 'platformFamily':'unix', 'platformOs':'macos', 'userAgent':'local-fixture'}
  elif method == 'account/read':
   email = 'changed@example.test' if fault == 'account' and request['id'] == 6 else 'fixture@example.test'
   result = {'requiresOpenaiAuth':True, 'account':{'type':'chatgpt','email':email,'planType':'pro'}}
  elif method == 'thread/start':
   result = {'thread':{'id':'actual-local-thread'}, 'model':request['params'].get('model'), 'reasoningEffort':request['params'].get('config',{}).get('model_reasoning_effort')}
   if fault == 'thread': request['id'] = 99
  elif method == 'turn/start':
   os.write(1, line)
   continue
  elif method == 'config/read':
   result = {'config':{'forced_login_method':'chatgpt','model_provider':'openai','model_providers':{}}}
   if fault == 'config': result['config']['chatgpt_base_url'] = 'https://example.invalid'
  else: raise Exception('inference or unknown request entered metadata fixture')
  response = json.dumps({'id':request['id'], 'result':result}).encode()
  if fault == 'duplicate': response = response.replace(b'"id": 1', b'"id": 1,"id": 1')
 else:
  method = request['request']['subtype']
  if method == 'initialize':
   result = {'pid':os.getpid() + (1 if fault == 'pid' else 0), 'account':{'apiProvider':'firstParty','email':'fixture@example.test','organization':'A name, never an orgId','subscriptionType':'pro'}}
  elif method == 'get_settings':
   result = {'effective':{},'sources':[],'applied':{}}
   if fault == 'config': result['effective']['apiKeyHelper'] = 'unqualified helper'
  else: raise Exception('inference or unknown request entered metadata fixture')
  response = json.dumps({'type':'control_response','response':{'request_id':request['request_id'],'subtype':'success','response':result}}).encode()
 os.write(1, response + b'\n' + (b'{' if fault == 'partial' else b''))
"#.into(), provider.into(), fault.into(), root.to_str().unwrap().into()];
    spec
}
fn observe_fixture(
    owner: &mut OrdinaryRuntimeOwner,
    provider: crate::ProviderKind,
    home: &Path,
) -> io::Result<()> {
    let original = owner.identity();
    owner.begin_metadata(&original, provider, home)?;
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        owner.write_metadata(&original)?;
        if owner.poll_metadata(&original)? {
            return Ok(());
        }
        assert!(
            Instant::now() < end,
            "local metadata fixture did not answer"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn codex_metadata_reads_original_process_twice_and_never_sends_turn() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let mut owner =
        OrdinaryRuntimeOwner::spawn(&bootstrap_specification(&home, "codex", "none")).unwrap();
    observe_fixture(&mut owner, crate::ProviderKind::Codex, &home).unwrap();
    assert!(matches!(
        owner.bootstrap_observation(),
        Some(BootstrapObservation::Codex { .. })
    ));
    assert!(owner.try_write_legacy(b"inference\n").is_err());
    assert!(owner
        .begin_metadata(&owner.identity(), crate::ProviderKind::Codex, &home)
        .is_err());
    assert!(!owner.first_input_complete());
}
#[test]
fn account_config_duplicate_and_partial_startup_fail_without_reconstruction() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    for fault in ["account", "config", "duplicate", "partial"] {
        let mut owner =
            OrdinaryRuntimeOwner::spawn(&bootstrap_specification(&home, "codex", fault)).unwrap();
        assert!(
            observe_fixture(&mut owner, crate::ProviderKind::Codex, &home).is_err(),
            "{fault}"
        );
        assert!(owner.bootstrap_observation().is_none());
        assert!(owner
            .claim_first_input(&owner.identity(), b"forbidden\n")
            .is_err());
        assert!(owner
            .write_first_slice(&owner.identity(), b"forbidden\n")
            .is_err());
        assert!(owner.write_metadata(&owner.identity()).is_err());
        assert!(owner.try_write_legacy(b"turn\n").is_err());
    }
}
#[test]
fn claude_process_observation_cannot_invent_exact_organization_identity() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let mut owner =
        OrdinaryRuntimeOwner::spawn(&bootstrap_specification(&home, "claude", "none")).unwrap();
    observe_fixture(&mut owner, crate::ProviderKind::Claude, &home).unwrap();
    assert!(matches!(
        owner.bootstrap_observation(),
        Some(BootstrapObservation::ClaudeExactAccountUnavailable { .. })
    ));
    assert!(!owner.first_input_complete());
    for fault in ["pid", "config"] {
        let mut owner =
            OrdinaryRuntimeOwner::spawn(&bootstrap_specification(&home, "claude", fault)).unwrap();
        assert!(observe_fixture(&mut owner, crate::ProviderKind::Claude, &home).is_err());
        assert!(owner.bootstrap_observation().is_none());
    }
}
#[test]
fn startup_stop_before_or_after_first_metadata_write_never_reopens_input() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    for written in [false, true] {
        let mut owner =
            OrdinaryRuntimeOwner::spawn(&bootstrap_specification(&home, "codex", "none")).unwrap();
        let id = owner.identity();
        owner
            .begin_metadata(&id, crate::ProviderKind::Codex, &home)
            .unwrap();
        if written {
            assert!(owner.write_metadata(&id).unwrap() > 0);
        }
        owner.fence_input();
        assert!(owner.write_metadata(&id).is_err());
        assert!(owner.poll_metadata(&id).is_err());
        assert!(owner.claim_first_input(&id, b"turn\n").is_err());
        assert!(owner.try_write_legacy(b"turn\n").is_err());
    }
    let mut owner =
        OrdinaryRuntimeOwner::spawn(&bootstrap_specification(&home, "codex", "none")).unwrap();
    owner.fence_input();
    assert!(owner
        .begin_metadata(&owner.identity(), crate::ProviderKind::Codex, &home)
        .is_err());
}
#[test]
fn explicit_credential_environment_never_enters_metadata_path() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let mut spec = bootstrap_specification(&home, "codex", "none");
    spec.environment
        .insert("OPENAI_API_KEY".into(), "synthetic-for-refusal-only".into());
    let mut owner = OrdinaryRuntimeOwner::spawn(&spec).unwrap();
    assert!(owner
        .begin_metadata(&owner.identity(), crate::ProviderKind::Codex, &home)
        .is_err());
    assert!(owner.bootstrap_observation().is_none());
}

fn new_thread(owner: &mut OrdinaryRuntimeOwner) -> io::Result<()> {
    let id = owner.identity();
    owner.begin_codex_thread(
        &id,
        CodexTurnInput {
            prompt: "immutable native prompt".into(),
            model: Some("fixture-model".into()),
            effort: Some("medium".into()),
            coordinator_tools: serde_json::json!([]),
        },
    )?;
    assert!(owner.claim_first_input(&id, b"out-of-order\n").is_err());
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        owner.write_metadata(&id)?;
        if owner.poll_metadata(&id)? {
            return Ok(());
        }
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn actual_new_thread_mints_only_one_bound_initial_frame() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut owner =
        OrdinaryRuntimeOwner::spawn(&bootstrap_specification(&root, "codex", "none")).unwrap();
    assert!(owner.try_write_legacy(b"bypass\n").is_err());
    observe_fixture(&mut owner, crate::ProviderKind::Codex, &root).unwrap();
    new_thread(&mut owner).unwrap();
    let id = owner.identity();
    let frame = owner.take_initial_frame(&id).unwrap();
    assert_eq!(frame.native_session(), "actual-local-thread");
    let value: serde_json::Value = serde_json::from_slice(frame.bytes()).unwrap();
    assert_eq!(value["method"], "turn/start");
    assert_eq!(
        value["params"]["input"][0]["text"],
        "immutable native prompt"
    );
    assert!(owner.take_initial_frame(&id).is_err());
    let mut replacement =
        OrdinaryRuntimeOwner::spawn(&bootstrap_specification(&root, "codex", "none")).unwrap();
    assert!(replacement
        .claim_initial_frame(&replacement.identity(), &frame)
        .is_err());
    owner.claim_initial_frame(&id, &frame).unwrap();
    assert_eq!(
        owner.write_first_slice(&id, frame.bytes()).unwrap(),
        frame.bytes().len()
    );
    echo(&mut owner, frame.bytes());
    assert!(owner.claim_initial_frame(&id, &frame).is_err());
}
#[test]
fn lost_frame_or_mismatched_thread_reply_cannot_restart_original_setup() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for fault in ["none", "thread"] {
        let mut owner =
            OrdinaryRuntimeOwner::spawn(&bootstrap_specification(&root, "codex", fault)).unwrap();
        observe_fixture(&mut owner, crate::ProviderKind::Codex, &root).unwrap();
        if fault == "none" {
            new_thread(&mut owner).unwrap();
            {
                let _lost = owner.take_initial_frame(&owner.identity()).unwrap();
            }
            assert!(owner.take_initial_frame(&owner.identity()).is_err());
        } else {
            assert!(new_thread(&mut owner).is_err());
        }
        assert!(new_thread(&mut owner).is_err());
        assert!(!owner.first_input_complete());
        assert!(owner.try_write_legacy(b"bypass\n").is_err());
    }
}
