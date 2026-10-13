//! Provider parity through the actual conversation broker. Default tests use a
//! deterministic CLI subprocess; account-backed tests require explicit opt-in.
use super::*;
use provider::{ApprovalDecision, RequestReply, RequestState};
use std::path::Path;

const CHECK_COMMAND: &str = "/usr/bin/python3 -m unittest -v";
const STOP_COMMAND: &str = "/usr/bin/python3 -u stop_probe.py";
const QUALIFIED_CLAUDE_VERSION: &str = "2.1.283";

struct Shutdown(Arc<ChatService>);
impl Drop for Shutdown {
    fn drop(&mut self) {
        self.0.lifecycle.shutdown();
    }
}

fn claude_request(f: &Fixture, prompt: &str, conversation: Option<String>) -> SendRequest {
    let mut request = f.request(prompt, conversation);
    request.provider = ChatProvider::Claude;
    request
}

fn reopen(f: &Fixture) -> Arc<ChatService> {
    Arc::new(
        ChatService::open(
            Backend {
                service: Arc::clone(&f.service.backend.service),
                session: Arc::clone(&f.service.backend.session),
                _application_lock: f.service.backend._application_lock.try_clone().unwrap(),
                workspace_root: f.service.backend.workspace_root.clone(),
                blobs: Arc::clone(&f.service.backend.blobs),
            },
            f.service.tools.clone(),
            Arc::default(),
        )
        .unwrap(),
    )
}

fn observe(
    f: &Fixture,
    service: &Arc<ChatService>,
    id: &str,
    allowed_commands: &[&str],
    approval_count: &mut usize,
    timeout: Duration,
    ready: impl Fn(&Conversation) -> bool,
) -> Conversation {
    let deadline = Instant::now() + timeout;
    loop {
        let chat = service
            .snapshot(&StatusRequest {
                project_id: f.project.clone(),
                conversation_id: Some(id.into()),
                command_id: None,
                provider: ChatProvider::Claude,
            })
            .unwrap()
            .conversation
            .unwrap();
        let turn = chat.turns.last().unwrap();
        for pending in &turn.requests {
            if pending.state != RequestState::Awaiting {
                continue;
            }
            let allowed =
                pending.kind == "command" && allowed_commands.contains(&pending.text.trim());
            service
                .reply(ReplyRequest {
                    project_id: f.project.clone(),
                    conversation_id: chat.id.clone(),
                    turn_id: turn.id.clone(),
                    request_id: pending.id.clone(),
                    command_id: Uuid::new_v4().to_string(),
                    response: RequestReply::Approval {
                        decision: if allowed {
                            ApprovalDecision::ApproveOnce
                        } else {
                            ApprovalDecision::Decline
                        },
                    },
                })
                .unwrap();
            assert!(allowed, "Unexpected fixture approval: {}", pending.kind);
            *approval_count += 1;
        }
        let settled =
            !turn.phase.active() && !service.inner.lock().unwrap().active.contains_key(&turn.id);
        if ready(&chat) || settled {
            return chat;
        }
        if Instant::now() >= deadline {
            service.lifecycle.shutdown();
            panic!("Claude broker qualification timed out in {:?}", turn.phase);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait(
    f: &Fixture,
    service: &Arc<ChatService>,
    id: &str,
    approvals: &mut usize,
    timeout: Duration,
) -> Conversation {
    observe(f, service, id, &[CHECK_COMMAND], approvals, timeout, |_| {
        false
    })
}

fn prepare(live: bool) -> Fixture {
    let mut f = Fixture::with_provider_current("unused");
    init_git(&f.root);
    fs::write(
        f.root.join("stop_probe.py"),
        "from pathlib import Path\nimport os\nimport time\nPath('stop-started').write_text(str(os.getpid()))\ntime.sleep(30)\nPath('stop-completed').write_text('unexpected completion')\n",
    )
    .unwrap();
    if live {
        Arc::get_mut(&mut f.service).unwrap().tools = Tools::discover();
    } else {
        let bin = f._temp.path().join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        let program = bin.join("claude");
        fs::write(
            &program,
            format!(
                "#!/usr/bin/python3\nVERSION={:?}\n{CLAUDE}",
                ChatProvider::Claude.version()
            ),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        Arc::get_mut(&mut f.service).unwrap().tools.timeout = Duration::from_secs(20);
    }
    f
}

fn check_turn(chat: &Conversation, index: usize, expected_tests: usize) {
    let turn = &chat.turns[index];
    assert_eq!(turn.phase, Phase::Completed, "{:?}", turn.error);
    assert_eq!(chat.provider, ChatProvider::Claude);
    assert!(turn.effective_model.is_some());
    assert!(turn.requests.iter().any(|r| {
        r.kind == "command"
            && r.text.trim() == CHECK_COMMAND
            && r.response
                == Some(RequestReply::Approval {
                    decision: ApprovalDecision::ApproveOnce,
                })
            && r.state == RequestState::Resolved
    }));
    assert!(turn.events.iter().any(|event| {
        event.kind == DemoEventKind::File && event.text.contains("calculator.py")
    }));
    assert!(
        turn.events.iter().any(|event| {
            event.kind == DemoEventKind::Command
                && event.text.contains(CHECK_COMMAND)
                && event.text.contains(&format!("Ran {expected_tests} test"))
                && event.text.contains("OK")
        }),
        "The broker must retain the actual Bash result, not just the assistant's success claim"
    );
}

fn complete_journey(live: bool) {
    let f = prepare(live);
    let _shutdown = Shutdown(Arc::clone(&f.service));
    let timeout = Duration::from_secs(if live { 240 } else { 20 });
    let mut approvals = 0;
    let prompt = format!("QUALIFY_FIRST. This is an authorized disposable CodeSwitchOS fixture. In your current directory use Write/Edit to create calculator.py with def add(a, b): return a + b and test_calculator.py with a Python unittest asserting add(2, 3) == 5. Use the native read_project_activity tool once. Then call Bash exactly with `{CHECK_COMMAND}` and no other command, without a cd prefix or command chaining. The host will approve only that command. Do not use network, install dependencies, change Git settings, commit, or edit stop_probe.py. Report the actual test output.");
    let sent = f.service.send(claude_request(&f, &prompt, None)).unwrap();
    assert!(sent.error.is_none(), "{:?}", sent.error);
    let id = sent.conversation.unwrap().id;
    let first = wait(&f, &f.service, &id, &mut approvals, timeout);
    check_turn(&first, 0, 1);
    assert_eq!(approvals, 1);
    let native_id = first.native_session.as_ref().unwrap().id.clone();
    let working_copy = first.working_copy.clone();
    let first_command = first.turns[0].command_id.clone();
    let first_event_count = first.turns[0].events.len();

    let reopened = reopen(&f);
    let _reopened_shutdown = Shutdown(Arc::clone(&reopened));
    let restored = reopened
        .snapshot(&StatusRequest {
            project_id: f.project.clone(),
            conversation_id: Some(id.clone()),
            command_id: Some(first_command),
            provider: ChatProvider::Claude,
        })
        .unwrap()
        .conversation
        .unwrap();
    assert_eq!(restored.turns.len(), 1);
    assert_eq!(restored.turns[0].events.len(), first_event_count);
    assert_eq!(restored.native_session.as_ref().unwrap().id, native_id);
    let prompt = format!("QUALIFY_SECOND. Continue the same disposable project. Add subtract(a, b) to calculator.py and a second unittest asserting subtract(7, 4) == 3; keep the existing add function and first test. Use the native read_project_activity tool once. Run only Bash exactly `{CHECK_COMMAND}` without cd or chaining. Do not use network, install, commit, or edit stop_probe.py. Report actual output.");
    let sent = reopened
        .send(claude_request(&f, &prompt, Some(id.clone())))
        .unwrap();
    assert!(sent.error.is_none(), "{:?}", sent.error);
    let second = wait(&f, &reopened, &id, &mut approvals, timeout);
    check_turn(&second, 1, 2);
    assert_eq!(approvals, 2);
    assert_eq!(second.native_session.as_ref().unwrap().id, native_id);
    assert_eq!(second.working_copy, working_copy);
    assert_eq!(second.turns[0].events.len(), first_event_count);
    // Independently observe the generated tests through the same bounded child
    // owner used by other fixture commands. Do not inherit host environment or
    // an actual provider home into this local Python check.
    let check_tools = Tools {
        home: f._temp.path().to_owned(),
        ..reopened.tools.clone()
    };
    let independent = run_child(
        &check_tools,
        Path::new("/usr/bin/python3"),
        &f.root,
        &["-m".into(), "unittest".into(), "-v".into()],
        Duration::from_secs(20),
        256 * 1024,
        &AtomicBool::new(false),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(independent.code, Some(0));
    assert!(!independent.uncertain);
    assert!(String::from_utf8_lossy(&independent.stderr).contains("Ran 2 tests"));
    // The provider wrote its tests too. Check actual function results against
    // host-authored expectations, including cases absent from the prompts.
    let oracle = run_child(
        &check_tools,
        Path::new("/usr/bin/python3"),
        &f.root,
        &[
            "-c".into(),
            "import calculator as c; assert c.add(2, 3) == 5; assert c.add(-2, 3) == 1; assert c.subtract(7, 4) == 3; assert c.subtract(-1, 2) == -3; print('Independent calculator expectations passed')".into(),
        ],
        Duration::from_secs(20),
        256 * 1024,
        &AtomicBool::new(false),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(oracle.code, Some(0));
    assert!(!oracle.uncertain);
    assert!(String::from_utf8_lossy(&oracle.stdout)
        .contains("Independent calculator expectations passed"));
    let activity = reopened
        .backend
        .service
        .project_activity(&reopened.backend.session, uuid(&f.project).unwrap())
        .unwrap();
    assert_eq!(activity.runs.len(), 2);
    for run in &activity.runs {
        assert!(
            activity.events.iter().any(|event| {
                event.run_id == Some(run.run_id)
                    && event
                        .text
                        .contains("requested a current shared project snapshot")
            }),
            "Each provider turn must invoke the native project tool"
        );
    }
    let prompt = format!("QUALIFY_STOP. Use Bash exactly `{STOP_COMMAND}`. The host will approve it and then interrupt this controlled fixture after the process begins. Do not invoke any other tool, modify files, change the command, or retry after interruption.");
    let sent = reopened
        .send(claude_request(&f, &prompt, Some(id.clone())))
        .unwrap();
    assert!(sent.error.is_none(), "{:?}", sent.error);
    let running = observe(
        &f,
        &reopened,
        &id,
        &[STOP_COMMAND],
        &mut approvals,
        timeout,
        |_| f.root.join("stop-started").exists(),
    );
    assert_eq!(approvals, 3);
    assert!(f.root.join("stop-started").exists());
    assert!(
        running.turns[2].phase.active(),
        "Stop must interrupt a running command"
    );
    let pid: i32 = fs::read_to_string(f.root.join("stop-started"))
        .unwrap()
        .parse()
        .unwrap();
    assert!(pid > 1);
    let stopped_status = reopened
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: id.clone(),
            turn_id: running.turns[2].id.clone(),
        })
        .unwrap();
    assert_eq!(stopped_status.provider, ChatProvider::Claude);
    let stopped = observe(
        &f,
        &reopened,
        &id,
        &[],
        &mut approvals,
        Duration::from_secs(10),
        |_| false,
    );
    assert_eq!(
        stopped.turns[2].phase,
        Phase::Stopped,
        "{:?}",
        stopped.turns[2].error
    );
    assert_eq!(stopped.native_session.as_ref().unwrap().id, native_id);
    assert!(!f.root.join("stop-completed").exists());
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let result = unsafe { libc::kill(pid, 0) };
        if result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Stopped provider left its fixture command alive"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("Claude broker: two real edit/check turns, exact shell approvals, scoped context calls, encrypted-journal reopen, same-session follow-up and running-command Stop passed; independent unittest exit0. live={live}");
}

#[test]
fn claude_broker_preserves_evidence_reopens_and_stops_owned_command() {
    complete_journey(false);
}

#[test]
fn claude_broker_rejects_unqualified_runtime_before_inference() {
    let f = prepare(false);
    let program = f._temp.path().join(".local/bin/claude");
    let source = fs::read_to_string(&program).unwrap();
    fs::write(
        &program,
        source.replace(
            &format!("VERSION={:?}", ChatProvider::Claude.version()),
            "VERSION='0.0.0-unqualified'",
        ),
    )
    .unwrap();
    let status = f
        .service
        .send(claude_request(&f, "Must not start", None))
        .unwrap();
    assert!(!status.signed_in);
    assert!(status.error.unwrap().contains("adapter supports"));
    assert!(status.conversation.is_none());
    assert!(!f.root.join("fixture-invocations").exists());
    assert!(f.service.inner.lock().unwrap().active.is_empty());
}

#[test]
#[ignore = "controlled Claude2.1.283 subscription broker qualification; set CODESWITCH_VERIFY_LIVE_CLAUDE=1"]
fn installed_claude_broker_edits_checks_reopens_and_stops() {
    assert_eq!(
        std::env::var("CODESWITCH_VERIFY_LIVE_CLAUDE").as_deref(),
        Ok("1")
    );
    assert_eq!(
        ChatProvider::Claude.version(),
        QUALIFIED_CLAUDE_VERSION,
        "Update this exact-version acceptance before qualifying another runtime"
    );
    let tools = Tools::discover();
    let program = ChatProvider::Claude
        .program(&tools)
        .expect("Claude must be installed");
    let version = run_child(
        &tools,
        &program,
        &tools.home,
        &["--version".into()],
        Duration::from_secs(8),
        16384,
        &AtomicBool::new(false),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(version.code, Some(0));
    assert!(!version.uncertain);
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        format!("{QUALIFIED_CLAUDE_VERSION} (Claude Code)")
    );
    provider::claude_account(&tools, &program)
        .expect("Official Claude subscription must be signed in");
    complete_journey(true);
}

#[test]
#[ignore = "read-only exact runtime/account/model qualification for both providers; set CODESWITCH_VERIFY_MODEL_CATALOGUE=1"]
fn installed_metadata_requires_both_qualified_provider_accounts() {
    assert_eq!(
        std::env::var("CODESWITCH_VERIFY_MODEL_CATALOGUE").as_deref(),
        Ok("1")
    );
    let mut f = Fixture::new("unused");
    Arc::get_mut(&mut f.service).unwrap().tools = Tools::discover();
    for provider in [ChatProvider::Codex, ChatProvider::Claude] {
        let status = f
            .service
            .status(StatusRequest {
                project_id: f.project.clone(),
                conversation_id: None,
                command_id: None,
                provider,
            })
            .unwrap();
        assert!(
            status.runtime_available && status.signed_in,
            "{} is not qualified: {:?}",
            provider.label(),
            status.error
        );
        assert_eq!(status.runtime_version.as_deref(), Some(provider.version()));
        let models = f
            .service
            .models(models::ModelsRequest {
                provider,
                refresh: true,
            })
            .unwrap();
        assert!(
            models.unavailable_reason.is_none(),
            "{:?}",
            models.unavailable_reason
        );
        assert!(
            !models.models.is_empty(),
            "{} returned no models",
            provider.label()
        );
        println!(
            "{} runtime={} signedIn=true models={}; no model turn submitted",
            provider.label(),
            provider.version(),
            models.models.len()
        );
    }
    assert!(f
        .service
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .is_empty());
    assert!(f.service.inner.lock().unwrap().active.is_empty());
}

const CLAUDE: &str = r#"
import json,os,pathlib,select,subprocess,sys
if '--version' in sys.argv: print(VERSION+' (Claude Code)');sys.exit(0)
if 'auth' in sys.argv:
 print(json.dumps({'loggedIn':True,'authMethod':'claude.ai','apiProvider':'firstParty','email':'fixture@example.test'}));sys.exit(0)
def send(v):print(json.dumps(v),flush=True)
def read():return json.loads(sys.stdin.readline())
with pathlib.Path('fixture-invocations').open('a') as log:log.write('started\n')
init=read();send({'type':'control_response','response':{'subtype':'success','request_id':init['request_id'],'response':{}}})
user=read();sid=user['session_id'];prompt=user['message']['content']
saved=pathlib.Path('fixture-native-session')
if saved.exists():
 assert '--resume' in sys.argv and saved.read_text()==sid
else:
 assert '--session-id' in sys.argv;saved.write_text(sid)
send({'type':'system','subtype':'init','session_id':sid,'model':'fixture-claude'})
send({**user,'isReplay':True,'parent_tool_use_id':None})
def tool(name,identity,data):send({'type':'assistant','session_id':sid,'message':{'id':'message-'+identity,'content':[{'type':'tool_use','id':identity,'name':name,'input':data}]}})
def result(identity,content,failed=False):send({'type':'user','session_id':sid,'message':{'content':[{'type':'tool_result','tool_use_id':identity,'content':content,'is_error':failed}]}})
def write(name,content):
 identity='write-'+name.replace('.','-');tool('Write',identity,{'file_path':str(pathlib.Path(name).absolute()),'content':content})
 pathlib.Path(name).write_text(content);result(identity,'File saved')
stop='QUALIFY_STOP' in prompt
if not stop:
 send({'type':'control_request','request_id':'mcp-activity','request':{'subtype':'mcp_message','server_name':'codeswitchos','message':{'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':'read_project_activity','arguments':{}}}}})
 response=read()['response'];assert response['request_id']=='mcp-activity'
 assert not response['response']['mcp_response']['result']['isError']
 second='QUALIFY_SECOND' in prompt
 if second:assert 'def add' in pathlib.Path('calculator.py').read_text()
 code='def add(a, b): return a + b\n'+('def subtract(a, b): return a - b\n' if second else '')
 tests='import unittest\nfrom calculator import *\nclass CalculatorTest(unittest.TestCase):\n    def test_add(self): self.assertEqual(add(2, 3), 5)\n'+('    def test_subtract(self): self.assertEqual(subtract(7, 4), 3)\n' if second else '')
 write('calculator.py',code);write('test_calculator.py',tests)
command='/usr/bin/python3 -u stop_probe.py' if stop else '/usr/bin/python3 -m unittest -v'
tool('Bash','bash-check',{'command':command})
send({'type':'control_request','request_id':'approve-check','request':{'subtype':'can_use_tool','tool_name':'Bash','input':{'command':command},'tool_use_id':'bash-check'}})
approval=read()['response'];assert approval['request_id']=='approve-check' and approval['response']['behavior']=='allow'
if stop:
 child=subprocess.Popen(['/usr/bin/python3','-u','stop_probe.py'])
 interruption=read();assert interruption['request']['subtype']=='interrupt'
 child.terminate();child.wait(timeout=5)
 send({'type':'control_response','response':{'subtype':'success','request_id':interruption['request_id'],'response':{}}});sys.exit(0)
check=subprocess.run(['/usr/bin/python3','-m','unittest','-v'],capture_output=True,text=True)
result('bash-check',check.stdout+check.stderr,check.returncode!=0)
send({'type':'assistant','session_id':sid,'message':{'id':'final-message','content':[{'type':'text','text':'Fixture checks completed.'}]}})
send({'type':'result','session_id':sid,'subtype':'success','is_error':False,'usage':{'input_tokens':5,'output_tokens':3}})
"#;
