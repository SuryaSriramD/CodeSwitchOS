//! Genuine disposable pipes/processes. Synthetic protocol metadata is not
//! provider/account/confinement qualification and these primitives grant nothing.
use super::*;
use std::{
    collections::BTreeMap,
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn specification(root: &Path, fault: &str) -> CommandSpec {
    let script = root.join("claude-local-protocol.py");
    std::fs::write(&script, r#"
import json, os, sys
fault = sys.argv[1]
for line in sys.stdin.buffer:
 request = json.loads(line)
 if request['type'] == 'user':
  request['isReplay'] = True
  request['message']['content'] = [{'type':'text','text':request['message']['content']}]
  response = request
 else:
  method = request['request']['subtype']
  if method == 'initialize':
   result = {'pid':os.getpid() + (1 if fault == 'pid' else 0), 'account':{'apiProvider':'firstParty','email':'fixture@example.test','organization':'A name, not orgId','subscriptionType':'pro'}}
  elif method == 'get_settings':
   result = {'effective':{},'sources':[],'applied':{}}
   if fault == 'config': result['effective']['apiKeyHelper'] = 'unsupported'
  else: raise Exception('unexpected local protocol input')
  response = {'type':'control_response','response':{'request_id':request['request_id'],'subtype':'success','response':result}}
 os.write(1,json.dumps(response).encode() + b'\n')
"#).unwrap();
    CommandSpec {
        program: Path::new("/usr/bin/python3").canonicalize().unwrap(),
        args: vec!["-u".into(), script.into_os_string(), fault.into()],
        cwd: root.to_path_buf(),
        environment: BTreeMap::new(),
        max_output_bytes: 256 * 1024,
    }
}
fn metadata(owner: &mut OrdinaryRuntimeOwner, root: &Path) -> io::Result<()> {
    let id = owner.identity();
    owner.begin_metadata(&id, ProviderKind::Claude, root)?;
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        owner.write_metadata(&id)?;
        if owner.poll_metadata(&id)? {
            return Ok(());
        }
        assert!(Instant::now() < end, "local Claude metadata timed out");
        thread::sleep(Duration::from_millis(1));
    }
}
fn input() -> ClaudeTurnInput {
    ClaudeTurnInput::new(
        "exact immutable prompt".into(),
        Some("fixture-model".into()),
        Some("low".into()),
    )
    .unwrap()
}
fn replay(frame: &NativeInitialFrame) -> Value {
    let mut v: Value = serde_json::from_slice(frame.bytes()).unwrap();
    v["isReplay"] = json!(true);
    v
}
#[test]
fn native_claude_frame_uses_original_cursor_and_exact_real_replay_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let input =
        ClaudeTurnInput::new("x".repeat(20 * 1024), Some("fixture-model".into()), None).unwrap();
    let mut spec = specification(&root, "none");
    input.bind_launch(&mut spec).unwrap();
    let mut owner = OrdinaryRuntimeOwner::spawn(&spec).unwrap();
    let id = owner.identity();
    metadata(&mut owner, &root).unwrap();
    assert!(matches!(
        owner.bootstrap_observation(),
        Some(BootstrapObservation::ClaudeExactAccountUnavailable { .. })
    ));
    owner.begin_claude_input(&id, input).unwrap();
    let frame = owner.take_initial_frame(&id).unwrap();
    owner.claim_initial_frame(&id, &frame).unwrap();
    assert!(owner
        .observe_claude_input_replay(&id, &frame, &replay(&frame))
        .is_err());
    let n = owner
        .write_first_slice(&id, &frame.bytes()[..16 * 1024])
        .unwrap();
    assert!(n > 0 && !owner.first_input_complete());
    assert!(owner
        .observe_claude_input_replay(&id, &frame, &replay(&frame))
        .is_err());
    let mut offset = n;
    let end = Instant::now() + Duration::from_secs(3);
    while offset < frame.bytes().len() {
        match owner.write_first_slice(
            &id,
            &frame.bytes()[offset..(offset + 16 * 1024).min(frame.bytes().len())],
        ) {
            Ok(n) => offset += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => panic!("{e}"),
        }
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(1));
    }
    assert!(owner.first_input_complete());
    assert!(owner.claim_initial_frame(&id, &frame).is_err());
    assert!(owner.write_first_slice(&id, frame.bytes()).is_err());
    let mut bytes = Vec::new();
    while !bytes.contains(&b'\n') {
        assert!(owner.poll().unwrap().is_none());
        for chunk in owner.take_stream_chunks() {
            assert_eq!(chunk.stream, crate::runner::ProcessStream::Stdout);
            bytes.extend(chunk.bytes);
        }
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(1));
    }
    let actual: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(owner
        .observe_claude_input_replay(&id, &frame, &actual)
        .unwrap());
    let mut changed = actual.clone();
    changed["session_id"] = json!("foreign");
    assert!(owner
        .observe_claude_input_replay(&id, &frame, &changed)
        .is_err());
    changed = actual.clone();
    changed["message"]["content"] = json!([{ "type":"text", "text":"different" }]);
    assert!(owner
        .observe_claude_input_replay(&id, &frame, &changed)
        .is_err());
    changed = actual;
    changed["uuid"] = json!("foreign");
    assert!(!owner
        .observe_claude_input_replay(&id, &frame, &changed)
        .unwrap());
}
#[test]
fn lost_frame_or_replacement_process_cannot_rebuild_native_claude_input() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let input = input();
    let mut spec = specification(&root, "none");
    input.bind_launch(&mut spec).unwrap();
    let mut owner = OrdinaryRuntimeOwner::spawn(&spec).unwrap();
    let mut replacement = OrdinaryRuntimeOwner::spawn(&spec).unwrap();
    metadata(&mut owner, &root).unwrap();
    metadata(&mut replacement, &root).unwrap();
    let id = owner.identity();
    owner.begin_claude_input(&id, input).unwrap();
    {
        let frame = owner.take_initial_frame(&id).unwrap();
        assert!(replacement
            .claim_initial_frame(&replacement.identity(), &frame)
            .is_err());
    }
    assert!(owner.take_initial_frame(&id).is_err());
    assert!(owner.begin_claude_input(&id, self::input()).is_err());
    assert!(owner.try_write_legacy(b"recreated user input\n").is_err());
    assert!(!owner.first_input_complete());
}
#[test]
fn launch_identity_settings_resume_and_duplicate_flags_refuse_without_mutation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let input = input();
    let spec = specification(&root, "none");
    for flag in [
        "--resume",
        "--continue",
        "-r",
        "-c",
        "--fork-session",
        "--session-id=foreign",
        "--model",
    ] {
        let mut changed = spec.clone();
        changed.args.push(flag.into());
        let before = changed.args.clone();
        assert!(input.bind_launch(&mut changed).is_err());
        assert_eq!(changed.args, before);
    }
    let mut bound = spec;
    input.bind_launch(&mut bound).unwrap();
    assert!(input.validate_launch(&bound).is_ok());
    assert!(self::input().validate_launch(&bound).is_err());
    for extra in ["--resume", "--session-id", "--model=foreign", "--effort"] {
        let mut changed = bound.clone();
        changed.args.push(extra.into());
        assert!(input.validate_launch(&changed).is_err());
    }
    let mut changed = bound;
    *changed.args.last_mut().unwrap() = "high".into();
    let mut owner = OrdinaryRuntimeOwner::spawn(&changed).unwrap();
    metadata(&mut owner, &root).unwrap();
    assert!(owner.begin_claude_input(&owner.identity(), input).is_err());
    assert!(owner
        .begin_claude_input(&owner.identity(), self::input())
        .is_err());
}
#[test]
fn pending_failed_metadata_and_original_stop_never_produce_claude_input() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for fault in ["pid", "config"] {
        let input = input();
        let mut spec = specification(&root, fault);
        input.bind_launch(&mut spec).unwrap();
        let mut owner = OrdinaryRuntimeOwner::spawn(&spec).unwrap();
        assert!(metadata(&mut owner, &root).is_err());
        assert!(owner.begin_claude_input(&owner.identity(), input).is_err());
        assert!(owner.take_initial_frame(&owner.identity()).is_err());
    }
    for pending in [true, false] {
        let input = input();
        let mut spec = specification(&root, "none");
        input.bind_launch(&mut spec).unwrap();
        let mut owner = OrdinaryRuntimeOwner::spawn(&spec).unwrap();
        if pending {
            owner
                .begin_metadata(&owner.identity(), ProviderKind::Claude, &root)
                .unwrap();
        } else {
            metadata(&mut owner, &root).unwrap();
            owner.fence_input();
        }
        assert!(owner.begin_claude_input(&owner.identity(), input).is_err());
        assert!(owner.take_initial_frame(&owner.identity()).is_err());
    }
}
#[test]
fn bounded_native_claude_input_rejects_invalid_content_and_settings() {
    for prompt in [
        "".into(),
        " ".into(),
        "x\0y".into(),
        "x".repeat(128 * 1024 + 1),
    ] {
        assert!(ClaudeTurnInput::new(prompt, None, None).is_err());
    }
    assert!(ClaudeTurnInput::new("valid".into(), Some("x\n".into()), None).is_err());
    let a = input();
    let b = input();
    assert_ne!(a.session, b.session);
    assert_ne!(a.message, b.message);
    assert!(a.retained_bytes().unwrap() > a.prompt().len());
}
