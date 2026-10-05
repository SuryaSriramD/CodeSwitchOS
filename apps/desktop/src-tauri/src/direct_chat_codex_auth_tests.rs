use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

const LOGIN: &str = "11111111-1111-4111-8111-111111111111";
const FOREIGN: &str = "22222222-2222-4222-8222-222222222222";
fn output(bytes: &[u8]) -> OutputChunk {
    OutputChunk {
        stream: ProcessStream::Stdout,
        bytes: bytes.to_vec(),
    }
}
fn frame(value: Value) -> Vec<u8> {
    let mut b = serde_json::to_vec(&value).unwrap();
    b.push(b'\n');
    b
}
fn completion(id: &str, success: bool) -> Value {
    json!({"method":"account/login/completed","params":{"loginId":id,"success":success,"error":null}})
}
fn browser_result() -> Value {
    json!({"type":"chatgpt","loginId":LOGIN,"authUrl":"https://auth.openai.com/oauth/authorize?response_type=code&state=private-state"})
}

#[test]
fn exact_flow_identity_and_native_only_urls_are_validated() {
    let browser = LoginStart::parse(browser_result(), CodexLoginFlow::Browser).unwrap();
    assert_eq!(browser.id, LOGIN);
    assert!(browser.code.is_none());
    assert!(LoginStart::parse(browser_result(), CodexLoginFlow::DeviceCode).is_err());
    let device = json!({"type":"chatgptDeviceCode","loginId":LOGIN,
        "verificationUrl":"https://auth.openai.com/codex/device","userCode":"ABCD-1234"});
    assert_eq!(
        LoginStart::parse(device.clone(), CodexLoginFlow::DeviceCode)
            .unwrap()
            .code
            .as_deref(),
        Some("ABCD-1234")
    );
    for id in ["", "not-a-uuid", "00000000-0000-0000-0000-000000000000"] {
        let mut bad = browser_result();
        bad["loginId"] = json!(id);
        assert!(LoginStart::parse(bad, CodexLoginFlow::Browser).is_err());
    }
    for code in [
        "",
        "ABCD\n1234",
        "paste bearer-token here",
        "λ",
        &"x".repeat(129),
    ] {
        let mut bad = device.clone();
        bad["userCode"] = json!(code);
        assert!(LoginStart::parse(bad, CodexLoginFlow::DeviceCode).is_err());
    }
    for url in [
        "http://auth.openai.com/oauth/authorize?response_type=code",
        "https://auth.openai.com.evil.invalid/oauth/authorize?response_type=code",
        "https://user@auth.openai.com/oauth/authorize?response_type=code",
        "https://auth.openai.com:444/oauth/authorize?response_type=code",
        "https://auth.openai.com/oauth/authorize?response_type=code#token",
        "https://auth.openai.com/oauth/authorize?response_type=code&response_type=token",
        "https://auth.openai.com/oauth/authorize?response_type=token",
        "https://auth.openai.com/other?response_type=code",
    ] {
        assert!(!approved_auth_url(url, CodexLoginFlow::Browser), "{url}");
    }
    assert!(!approved_auth_url(
        "https://auth.openai.com/codex/device?token=secret",
        CodexLoginFlow::DeviceCode
    ));
}

#[test]
fn early_completion_is_bounded_exact_and_cannot_replace_start_response() {
    let mut protocol = Protocol::default();
    protocol.sent.insert(3);
    let bytes = [
        frame(completion(FOREIGN, true)),
        frame(completion(LOGIN, true)),
        frame(json!({"method":"account/updated","params":{"authMode":"chatgpt"}})),
        frame(json!({"id":3,"result":browser_result()})),
    ]
    .concat();
    for part in bytes.chunks(7) {
        protocol.push(output(part)).unwrap();
    }
    let login = LoginStart::parse(
        protocol.responses.remove(&3).unwrap(),
        CodexLoginFlow::Browser,
    )
    .unwrap();
    assert_eq!(protocol.completions.get(&login.id), Some(&true));
    // A different completion remains metadata, never another attempt's result.
    let mut only_foreign = Protocol::default();
    only_foreign
        .push(output(&frame(completion(FOREIGN, true))))
        .unwrap();
    assert!(!only_foreign.completions.contains_key(LOGIN));
    protocol
        .push(output(&frame(completion(LOGIN, true))))
        .unwrap();
    assert!(protocol
        .push(output(&frame(completion(LOGIN, false))))
        .is_err());
    let mut bounded = Protocol::default();
    for _ in 0..MAX_EARLY_COMPLETIONS {
        bounded
            .push(output(&frame(completion(
                &Uuid::new_v4().to_string(),
                true,
            ))))
            .unwrap();
    }
    assert!(bounded
        .push(output(&frame(completion(
            &Uuid::new_v4().to_string(),
            true
        ))))
        .is_err());
}

#[test]
fn malformed_foreign_responses_requests_and_secret_errors_fail_closed() {
    for value in [
        json!({"id":99,"result":{}}),
        json!({"id":1,"method":"item/tool/call","params":{"secret":"do-not-expose"}}),
        json!({"method":"account/login/completed","params":{"loginId":LOGIN,"success":"yes"}}),
        json!({"method":"account/login/completed","params":{"loginId":"wrong","success":true}}),
        json!({"id":1,"error":{"message":"private-secret https://evil.invalid"}}),
    ] {
        let mut protocol = Protocol::default();
        protocol.sent.insert(1);
        let error = protocol.push(output(&frame(value))).unwrap_err();
        assert!(!error.contains("private-secret"));
        assert!(!error.contains("evil.invalid"));
        assert!(protocol.error.is_some());
    }
    let mut incomplete = Protocol::default();
    incomplete.push(output(b"{\"partial\":")).unwrap();
    assert!(incomplete.decoder.finish().is_err());
    let mut oversized = Protocol::default();
    assert!(oversized
        .push(OutputChunk {
            stream: ProcessStream::Stderr,
            bytes: vec![b'x'; MAX_OUTPUT + 1]
        })
        .is_err());
    let mut duplicate = Protocol::default();
    duplicate.sent.insert(1);
    duplicate
        .push(output(&frame(json!({"id":1,"result":{}}))))
        .unwrap();
    assert!(duplicate
        .push(output(&frame(json!({"id":1,"result":{}}))))
        .is_err());
}

#[test]
fn account_mode_is_observed_independently_of_success_messages() {
    assert_eq!(
        account_state(&json!({"account":null,"requiresOpenaiAuth":true})).unwrap(),
        AccountState::SignedOut
    );
    assert_eq!(
        account_state(
            &json!({"account":{"type":"chatgpt","email":null,"planType":"unknown"},"requiresOpenaiAuth":true})
        )
        .unwrap(),
        AccountState::Chatgpt
    );
    assert_eq!(
        account_state(&json!({"account":{"type":"apiKey"},"requiresOpenaiAuth":false})).unwrap(),
        AccountState::Other
    );
    assert!(account_state(&json!({"account":{"type":"chatgpt"}})).is_err());
    for account in [
        json!({"type":"chatgpt"}),
        json!({"type":"chatgpt","email":null}),
        json!({"type":"chatgpt","planType":"plus"}),
        json!({"type":"chatgpt","email":42,"planType":"plus"}),
        json!({"type":"chatgpt","email":"line\nsecret","planType":"plus"}),
        json!({"type":"chatgpt","email":null,"planType":null}),
        json!({"type":"chatgpt","email":null,"planType":"future"}),
        json!({"type":"chatgpt","email":"x".repeat(513),"planType":"plus"}),
    ] {
        assert!(account_state(&json!({"account":account,"requiresOpenaiAuth":true})).is_err());
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    tools: Tools,
}
impl Fixture {
    fn new(mode: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().to_path_buf();
        let executable = home.join("codex-fixture");
        fs::write(
            &executable,
            format!(
                "#!/usr/bin/python3\nMODE={mode:?}\nVERSION={:?}\n{RUNTIME}",
                provider::ChatProvider::Codex.version()
            ),
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            _root: root,
            tools: Tools {
                codex: Some(executable),
                git: None,
                home,
                path: "/usr/bin:/bin".into(),
                timeout: Duration::from_secs(5),
            },
        }
    }
    fn start(
        &self,
        broker: &Arc<CodexLoginBroker>,
        id: &str,
        flow: CodexLoginFlow,
    ) -> Result<CodexLoginStatus> {
        broker.start(
            CodexLoginStartRequest {
                command_id: id.into(),
                flow,
            },
            self.tools.clone(),
            None,
        )
    }
    fn events(&self) -> Vec<Value> {
        fs::read_to_string(self.tools.home.join("requests.jsonl"))
            .unwrap_or_default()
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    fn starts(&self) -> usize {
        self.events()
            .iter()
            .filter(|v| v["method"] == "account/login/start")
            .count()
    }
    fn assert_auth_only(&self) {
        let events = self.events();
        assert!(!events.is_empty());
        for v in events {
            assert!(
                matches!(
                    v["method"].as_str(),
                    Some(
                        "initialize"
                            | "initialized"
                            | "account/read"
                            | "account/login/start"
                            | "account/login/cancel"
                    )
                ),
                "unexpected outbound RPC: {}",
                v["method"]
            );
            if v["method"] == "account/read" {
                assert_eq!(v["params"]["refreshToken"], false);
            }
            if v["method"] == "account/login/start" {
                assert!(matches!(
                    v["params"]["type"].as_str(),
                    Some("chatgpt" | "chatgptDeviceCode")
                ));
                assert_eq!(v["params"].as_object().unwrap().len(), 1);
            }
        }
        let launches = fs::read_to_string(self.tools.home.join("launches.jsonl")).unwrap();
        for line in launches.lines() {
            let args: Vec<String> = serde_json::from_str(line).unwrap();
            assert_eq!(
                args,
                [
                    "app-server",
                    "--stdio",
                    "-c",
                    "analytics.enabled=false",
                    "-c",
                    "model_provider=\"openai\"",
                    "-c",
                    "mcp_servers={}",
                    "-c",
                    "features.multi_agent=false"
                ]
            );
        }
    }
}
fn wait(
    broker: &CodexLoginBroker,
    predicate: impl Fn(&CodexLoginStatus) -> bool,
) -> CodexLoginStatus {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let status = broker.status().unwrap();
        if predicate(&status) {
            return status;
        }
        assert!(Instant::now() < deadline, "last bounded status: {status:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn terminal(broker: &CodexLoginBroker) -> CodexLoginStatus {
    wait(broker, |s| !s.phase.active())
}

#[test]
fn browser_and_device_complete_only_after_fresh_account_read_without_inference() {
    for (mode, flow) in [
        ("normal", CodexLoginFlow::Browser),
        ("early", CodexLoginFlow::Browser),
        ("normal", CodexLoginFlow::DeviceCode),
    ] {
        let fixture = Fixture::new(mode);
        let broker = Arc::new(CodexLoginBroker::default());
        let id = Uuid::new_v4().to_string();
        assert_eq!(
            fixture.start(&broker, &id, flow).unwrap().id.as_deref(),
            Some(id.as_str())
        );
        let status = terminal(&broker);
        assert_eq!(
            status.phase,
            CodexLoginPhase::Completed,
            "{mode}: {status:?}"
        );
        assert_eq!(status.id.as_deref(), Some(id.as_str()));
        assert!(status.device_code.is_none());
        assert!(!status.can_open_browser);
        assert_eq!(fixture.starts(), 1);
        assert_eq!(
            fixture
                .events()
                .iter()
                .filter(|v| v["method"] == "account/read")
                .count(),
            2
        );
        assert_eq!(
            fixture.start(&broker, &id, flow).unwrap().phase,
            CodexLoginPhase::Completed
        );
        assert!(fixture
            .start(
                &broker,
                &id,
                if flow == CodexLoginFlow::Browser {
                    CodexLoginFlow::DeviceCode
                } else {
                    CodexLoginFlow::Browser
                }
            )
            .is_err());
        assert_eq!(fixture.starts(), 1);
        fixture.assert_auth_only();
    }
}

#[test]
fn success_without_persisted_chatgpt_account_and_foreign_completion_remain_unconfirmed() {
    let fixture = Fixture::new("false-success");
    let broker = Arc::new(CodexLoginBroker::default());
    fixture
        .start(
            &broker,
            &Uuid::new_v4().to_string(),
            CodexLoginFlow::Browser,
        )
        .unwrap();
    assert_eq!(terminal(&broker).phase, CodexLoginPhase::Unconfirmed);
    fixture.assert_auth_only();
    let foreign = Fixture::new("foreign");
    let broker = Arc::new(CodexLoginBroker::default());
    let first = foreign
        .start(
            &broker,
            &Uuid::new_v4().to_string(),
            CodexLoginFlow::Browser,
        )
        .unwrap();
    let waiting = wait(&broker, |s| s.phase == CodexLoginPhase::Waiting);
    assert_eq!(waiting.id, first.id);
    assert!(waiting.can_open_browser);
    broker
        .cancel(CodexLoginRequest {
            id: first.id.unwrap(),
        })
        .unwrap();
    assert_eq!(terminal(&broker).phase, CodexLoginPhase::Cancelled);
    foreign.assert_auth_only();
}

#[test]
fn cancellation_racing_success_never_logs_out_or_relabels_original_attempt() {
    let fixture = Fixture::new("cancel-race");
    let broker = Arc::new(CodexLoginBroker::default());
    let id = Uuid::new_v4().to_string();
    fixture
        .start(&broker, &id, CodexLoginFlow::DeviceCode)
        .unwrap();
    let waiting = wait(&broker, |s| s.phase == CodexLoginPhase::Waiting);
    assert_eq!(waiting.device_code.as_deref(), Some("ABCD-1234"));
    assert!(!serde_json::to_string(&waiting)
        .unwrap()
        .contains("private-state"));
    assert!(fixture
        .start(
            &broker,
            &Uuid::new_v4().to_string(),
            CodexLoginFlow::DeviceCode
        )
        .is_err());
    let cancelled = broker.cancel(CodexLoginRequest { id: id.clone() }).unwrap();
    assert_eq!(cancelled.phase, CodexLoginPhase::Cancelling);
    assert!(cancelled.device_code.is_none());
    assert!(!cancelled.can_open_browser);
    assert!(broker
        .open_browser(CodexLoginRequest { id: id.clone() })
        .is_err());
    assert_eq!(terminal(&broker).phase, CodexLoginPhase::Cancelled);
    assert!(fixture.tools.home.join("signed-in").exists());
    assert_eq!(
        fixture
            .start(&broker, &id, CodexLoginFlow::DeviceCode)
            .unwrap()
            .phase,
        CodexLoginPhase::Cancelled
    );
    assert_eq!(fixture.starts(), 1);
    let cancel: Vec<Value> = fixture
        .events()
        .into_iter()
        .filter(|v| v["method"] == "account/login/cancel")
        .collect();
    assert_eq!(cancel.len(), 1);
    assert_eq!(cancel[0]["params"]["loginId"], LOGIN);
    fixture.assert_auth_only();
}

#[test]
fn lost_start_reply_is_retained_and_cannot_dispatch_another_login() {
    let fixture = Fixture::new("lost-start");
    let broker = Arc::new(CodexLoginBroker::default());
    let id = Uuid::new_v4().to_string();
    fixture
        .start(&broker, &id, CodexLoginFlow::Browser)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while fixture.starts() == 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(broker.status().unwrap().id.as_deref(), Some(id.as_str()));
    broker.cancel(CodexLoginRequest { id: id.clone() }).unwrap();
    assert_eq!(terminal(&broker).phase, CodexLoginPhase::Unconfirmed);
    assert_eq!(
        fixture
            .start(&broker, &id, CodexLoginFlow::Browser)
            .unwrap()
            .phase,
        CodexLoginPhase::Unconfirmed
    );
    assert!(fixture
        .start(
            &broker,
            &Uuid::new_v4().to_string(),
            CodexLoginFlow::Browser
        )
        .is_err());
    assert_eq!(fixture.starts(), 1);
    fixture.assert_auth_only();
}

#[test]
fn existing_chatgpt_account_never_starts_login_and_api_mode_is_not_replaced() {
    let fixture = Fixture::new("normal");
    fs::write(fixture.tools.home.join("signed-in"), "").unwrap();
    let broker = Arc::new(CodexLoginBroker::default());
    fixture
        .start(
            &broker,
            &Uuid::new_v4().to_string(),
            CodexLoginFlow::Browser,
        )
        .unwrap();
    assert_eq!(terminal(&broker).phase, CodexLoginPhase::Completed);
    assert_eq!(fixture.starts(), 0);
    fixture.assert_auth_only();
    let fixture = Fixture::new("api-key");
    let broker = Arc::new(CodexLoginBroker::default());
    fixture
        .start(
            &broker,
            &Uuid::new_v4().to_string(),
            CodexLoginFlow::Browser,
        )
        .unwrap();
    assert_eq!(terminal(&broker).phase, CodexLoginPhase::Failed);
    assert_eq!(fixture.starts(), 0);
    fixture.assert_auth_only();
}

#[test]
fn bounded_timeout_uses_exact_cancel_and_shutdown_stays_responsive() {
    let fixture = Fixture::new("waiting");
    let broker = CodexLoginBroker::default();
    let outcome = broker.run(
        &Uuid::new_v4().to_string(),
        CodexLoginFlow::Browser,
        &fixture.tools,
        &AtomicBool::new(false),
        Duration::from_millis(500),
    );
    assert_eq!(outcome.phase, CodexLoginPhase::Failed);
    assert!(outcome.message.contains("time limit"));
    fixture.assert_auth_only();
    let fixture = Fixture::new("waiting");
    let broker = Arc::new(CodexLoginBroker::default());
    fixture
        .start(
            &broker,
            &Uuid::new_v4().to_string(),
            CodexLoginFlow::Browser,
        )
        .unwrap();
    wait(&broker, |s| s.phase == CodexLoginPhase::Waiting);
    broker.shutdown();
    assert!(!terminal(&broker).phase.active());
    assert!(fixture
        .start(
            &broker,
            &Uuid::new_v4().to_string(),
            CodexLoginFlow::Browser
        )
        .is_err());
    fixture.assert_auth_only();
}

#[test]
fn server_requests_and_truncated_final_frames_never_create_dispatch_or_success() {
    for mode in ["server-request", "truncated", "wrong-id"] {
        let fixture = Fixture::new(mode);
        let broker = Arc::new(CodexLoginBroker::default());
        fixture
            .start(
                &broker,
                &Uuid::new_v4().to_string(),
                CodexLoginFlow::Browser,
            )
            .unwrap();
        let status = terminal(&broker);
        assert_eq!(
            status.phase,
            CodexLoginPhase::Unconfirmed,
            "{mode}: {status:?}"
        );
        let serialized = serde_json::to_string(&status).unwrap();
        assert!(!serialized.contains("private-secret"));
        assert!(!serialized.contains("private-state"));
        fixture.assert_auth_only();
    }
}

#[test]
fn retained_status_is_bounded_and_cancel_wins_late_terminal_publication() {
    let broker = CodexLoginBroker::default();
    let id = Uuid::new_v4().to_string();
    let stop = Arc::new(AtomicBool::new(true));
    broker.inner.lock().unwrap().attempts.insert(
        id.clone(),
        Attempt {
            status: CodexLoginStatus {
                id: Some(id.clone()),
                flow: Some(CodexLoginFlow::Browser),
                phase: CodexLoginPhase::Cancelling,
                message: "stopping".into(),
                can_open_browser: false,
                device_code: None,
            },
            stop,
            browser_url: None,
        },
    );
    broker.inner.lock().unwrap().current = Some(id.clone());
    broker.finish(
        &id,
        End {
            phase: CodexLoginPhase::Completed,
            message: "late success".into(),
        },
    );
    assert_eq!(broker.status().unwrap().phase, CodexLoginPhase::Cancelled);
    let fixture = Fixture::new("normal");
    let broker = Arc::new(CodexLoginBroker::default());
    for _ in 0..MAX_ATTEMPTS {
        let id = Uuid::new_v4().to_string();
        broker.inner.lock().unwrap().attempts.insert(
            id.clone(),
            Attempt {
                status: CodexLoginStatus {
                    id: Some(id),
                    flow: Some(CodexLoginFlow::Browser),
                    phase: CodexLoginPhase::Failed,
                    message: "fixture".into(),
                    can_open_browser: false,
                    device_code: None,
                },
                stop: Arc::new(AtomicBool::new(false)),
                browser_url: None,
            },
        );
    }
    assert!(fixture
        .start(
            &broker,
            &Uuid::new_v4().to_string(),
            CodexLoginFlow::Browser
        )
        .is_err());
    assert_eq!(fixture.starts(), 0);
}

#[test]
fn failed_completion_is_retained_and_explicit_new_attempt_requires_another_id() {
    let fixture = Fixture::new("rejected");
    let broker = Arc::new(CodexLoginBroker::default());
    let original = Uuid::new_v4().to_string();
    fixture
        .start(&broker, &original, CodexLoginFlow::Browser)
        .unwrap();
    assert_eq!(terminal(&broker).phase, CodexLoginPhase::Failed);
    assert_eq!(
        fixture
            .start(&broker, &original, CodexLoginFlow::Browser)
            .unwrap()
            .phase,
        CodexLoginPhase::Failed
    );
    assert_eq!(fixture.starts(), 1);
    fixture
        .start(
            &broker,
            &Uuid::new_v4().to_string(),
            CodexLoginFlow::Browser,
        )
        .unwrap();
    assert_eq!(terminal(&broker).phase, CodexLoginPhase::Failed);
    assert_eq!(fixture.starts(), 2);
    fixture.assert_auth_only();
}

#[test]
fn browser_dispatch_revalidates_snapshot_after_cancel_finish_or_replacement() {
    for change in ["cancel", "finish", "url", "shutdown"] {
        let broker = CodexLoginBroker::default();
        let id = Uuid::new_v4().to_string();
        broker.inner.lock().unwrap().attempts.insert(
            id.clone(),
            Attempt {
                status: CodexLoginStatus {
                    id: Some(id.clone()),
                    flow: Some(CodexLoginFlow::Browser),
                    phase: CodexLoginPhase::Waiting,
                    message: "waiting".into(),
                    can_open_browser: true,
                    device_code: None,
                },
                stop: Arc::new(AtomicBool::new(false)),
                browser_url: Some(zeroize::Zeroizing::new(
                    "https://auth.openai.com/oauth/authorize?response_type=code&state=original"
                        .into(),
                )),
            },
        );
        let (url, flow) = broker.browser_snapshot(&id).unwrap();
        // Deterministic barrier between capture and the actual dispatch gate.
        match change {
            "cancel" => {
                broker.cancel(CodexLoginRequest { id: id.clone() }).unwrap();
            }
            "finish" => broker.finish(&id, End::failed("finished")),
            "url" => {
                broker
                    .inner
                    .lock()
                    .unwrap()
                    .attempts
                    .get_mut(&id)
                    .unwrap()
                    .browser_url = Some(zeroize::Zeroizing::new(
                    "https://auth.openai.com/oauth/authorize?response_type=code&state=replaced"
                        .into(),
                ))
            }
            _ => broker.closing.store(true, Ordering::Release),
        }
        let called = AtomicBool::new(false);
        assert!(broker
            .dispatch_browser(&id, flow, &url, || {
                called.store(true, Ordering::Release);
                Ok(())
            })
            .is_err());
        assert!(!called.load(Ordering::Acquire), "{change}");
    }
}

#[test]
fn cancellation_before_start_never_sends_an_authentication_request() {
    let fixture = Fixture::new("normal");
    let broker = CodexLoginBroker::default();
    let outcome = broker.run(
        &Uuid::new_v4().to_string(),
        CodexLoginFlow::Browser,
        &fixture.tools,
        &AtomicBool::new(true),
        Duration::from_secs(1),
    );
    assert_eq!(outcome.phase, CodexLoginPhase::Cancelled);
    assert_eq!(fixture.starts(), 0);
    assert!(fixture.events().is_empty());
}

const RUNTIME: &str = r#"
import json, os, pathlib, sys
if sys.argv[1:] == ['--version']:
 print('codex-cli '+VERSION); sys.exit(0)
home=pathlib.Path(os.environ['HOME'])
with (home/'launches.jsonl').open('a') as f: f.write(json.dumps(sys.argv[1:])+'\n')
LOGIN='11111111-1111-4111-8111-111111111111'
FOREIGN='22222222-2222-4222-8222-222222222222'
def send(v): print(json.dumps(v),flush=True)
def complete(login=LOGIN,success=True): send({'method':'account/login/completed','params':{'loginId':login,'success':success,'error':None}})
for line in sys.stdin:
 v=json.loads(line)
 with (home/'requests.jsonl').open('a') as f: f.write(json.dumps(v)+'\n')
 method=v['method']; ident=v.get('id')
 if method=='initialize': send({'id':ident,'result':{'userAgent':'fixture'}})
 elif method=='initialized': pass
 elif method=='account/read':
  account={'type':'chatgpt','email':'fixture@example.invalid','planType':'plus'} if (home/'signed-in').exists() else None
  if MODE=='api-key': account={'type':'apiKey'}
  send({'id':ident,'result':{'account':account,'requiresOpenaiAuth':True}})
 elif method=='account/login/start':
  if MODE=='lost-start': continue
  flow=v['params']['type']
  result={'type':flow,'loginId':LOGIN}
  if flow=='chatgpt': result['authUrl']='https://auth.openai.com/oauth/authorize?response_type=code&state=private-state'
  else: result.update(verificationUrl='https://auth.openai.com/codex/device',userCode='ABCD-1234')
  if MODE=='early':
   (home/'signed-in').write_text('fixture')
   complete(); send({'method':'account/updated','params':{'authMode':'chatgpt'}})
  send({'id':ident,'result':result})
  if MODE=='normal':
   (home/'signed-in').write_text('fixture'); complete(); send({'method':'account/updated','params':{'authMode':'chatgpt'}})
  elif MODE=='false-success': complete()
  elif MODE=='rejected': complete(success=False)
  elif MODE=='foreign': complete(FOREIGN)
  elif MODE=='server-request': send({'id':99,'method':'item/tool/call','params':{'secret':'private-secret'}})
  elif MODE=='wrong-id': send({'id':99,'result':{'secret':'private-secret'}})
  elif MODE=='truncated': sys.stdout.write('{"private-secret":'); sys.stdout.flush(); sys.exit(0)
 elif method=='account/login/cancel':
  if v['params']['loginId']!=LOGIN: sys.exit(21)
  if MODE=='cancel-race':
   (home/'signed-in').write_text('fixture'); complete(); send({'id':ident,'result':{'status':'notFound'}})
  else:
   send({'id':ident,'result':{'status':'canceled'}}); complete(success=False)
 else: sys.exit(22)
"#;
