use super::*;
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_storage::Store;
use fs2::FileExt;
use std::{fs, os::unix::fs::PermissionsExt};

#[path = "direct_chat_codex_drain_tests.rs"]
mod codex_drain_tests;
#[path = "direct_chat_codex_stop_tests.rs"]
mod codex_stop_tests;
#[path = "direct_chat_connection_tests.rs"]
mod connection_tests;
#[path = "direct_chat_provider_acceptance_tests.rs"]
mod provider_acceptance;
#[path = "direct_chat_qualification_tests.rs"]
mod qualification;
#[path = "direct_chat_stop_write_tests.rs"]
mod stop_write_tests;

struct Fixture {
    _temp: tempfile::TempDir,
    service: Arc<ChatService>,
    project: String,
    root: PathBuf,
}
impl Fixture {
    // Multi-copy tests deliberately hold provider processes while Git snapshots
    // and encrypted admission receipts are prepared. Their lifetime must outlast
    // that setup; the short default remains useful for ordinary protocol tests.
    fn held_with_provider_current(mode: &str) -> Self {
        let mut fixture = Self::with_provider_current(mode);
        Arc::get_mut(&mut fixture.service).unwrap().tools.timeout = Duration::from_secs(30);
        fixture
    }

    fn with_provider_current(mode: &str) -> Self {
        Self::new_with_current_provider(mode, true)
    }

    fn new(mode: &str) -> Self {
        Self::new_with_current_provider(mode, false)
    }

    fn new_with_current_provider(mode: &str, current_provider: bool) -> Self {
        let temp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let backend = if current_provider {
            let native =
                crate::runtime_policy_fixture::provider_current_backend(temp.path(), &[71; 32]);
            Backend {
                service: native.service,
                session: native.session,
                _application_lock: native._application_lock,
                workspace_root: native.workspace_root,
                blobs: native.blobs,
            }
        } else {
            let coordinator = Arc::new(crate::runtime_policy_fixture::coordinator(
                Store::open(temp.path().join("state.db"), &[71; 32]).unwrap(),
            ));
            let session = Arc::new(coordinator.begin_execution_lifecycle().unwrap());
            crate::startup::initialize_admission_fixture(&coordinator, &session);
            let lock = File::create(temp.path().join("application.lock")).unwrap();
            lock.try_lock_exclusive().unwrap();
            Backend {
                service: coordinator,
                session,
                _application_lock: lock.into(),
                workspace_root: temp.path().join("workspaces"),
                blobs: Arc::new(
                    codeswitch_storage::BlobStore::open(temp.path().join("blobs"), &[71; 32])
                        .unwrap(),
                ),
            }
        };
        let root = temp.path().join("project");
        fs::create_dir(&root).unwrap();
        let program = temp.path().join("codex");
        fs::write(
            &program,
            format!("#!/usr/bin/python3\nMODE={mode:?}\n{CODEX}"),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let snapshot = backend
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Conversation fixture".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let service = Arc::new(
            ChatService::open(
                backend,
                Tools {
                    codex: Some(program),
                    git: Some("/usr/bin/git".into()),
                    home: temp.path().into(),
                    path: "/usr/bin:/bin".into(),
                    timeout: Duration::from_secs(5),
                },
                Arc::default(),
            )
            .unwrap(),
        );
        if current_provider {
            // Complete setup reads on the actual current namespace after the
            // project/journal initialization, before any test turn is prepared.
            crate::runtime_policy_fixture::warm_provider_current(
                &service.backend.service,
                &service.backend.session,
                &service.backend._application_lock,
            );
        }
        Self {
            _temp: temp,
            service,
            project: snapshot.project.unwrap().id,
            root,
        }
    }
    fn request(&self, prompt: &str, conversation_id: Option<String>) -> SendRequest {
        SendRequest {
            settings: None,
            project_id: self.project.clone(),
            conversation_id,
            command_id: Uuid::new_v4().to_string(),
            prompt: prompt.into(),
            provider: ChatProvider::Codex,
            parallel_enabled: false,
            working_copy_id: None,
            selected_skill: None,
            recall: None,
        }
    }
    fn status(&self, id: Option<String>, command: Option<String>) -> Status {
        self.service
            .status(StatusRequest {
                project_id: self.project.clone(),
                conversation_id: id,
                command_id: command,
                provider: ChatProvider::Codex,
            })
            .unwrap()
    }
    fn start(&self, prompt: &str) -> Conversation {
        self.service
            .send(self.request(prompt, None))
            .unwrap()
            .conversation
            .unwrap()
    }
    #[track_caller]
    fn wait(&self, id: &str) -> Conversation {
        self.until(|| {
            let c = self.status(Some(id.into()), None).conversation.unwrap();
            (!c.turns.last().unwrap().phase.active()
                && !self
                    .service
                    .inner
                    .lock()
                    .unwrap()
                    .active
                    .contains_key(&c.turns.last().unwrap().id))
            .then_some(c)
        })
    }
    #[track_caller]
    fn until<T>(&self, mut f: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(Instant::now() < deadline, "fixture did not settle");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn await_request(&self, id: &str) -> Conversation {
        self.until(|| {
            let c = self.status(Some(id.into()), None).conversation.unwrap();
            (!c.turns[0].requests.is_empty()).then_some(c)
        })
    }
}
// Synthetic native protocol, no model/authentication calls. The real process
// owner, pipes, encrypted store, scheduler and writer leases remain exercised.
const CODEX: &str = r#"
import json,sys,os,pathlib,time,subprocess,signal
child=None
delayed_interrupt=None
if '--version' in sys.argv: print('codex-cli 0.153.4');sys.exit(0)
if 'login' in sys.argv:
 print('Logged in using ChatGPT' if MODE!='signedout' else 'Not signed in',file=sys.stderr);sys.exit(1 if MODE=='signedout' else 0)
def send(v): print(json.dumps(v),flush=True)
def done(status='completed'):
 send({'method':'turn/completed','params':{'threadId':'fixture-session','turn':{'id':'fixture-turn','status':status}}})
def command_event(method,id,command,**extra):
 send({'method':method,'params':{'threadId':'fixture-session','turnId':'fixture-turn','item':{'id':id,'type':'commandExecution','command':command,**extra}}})
# Small closing-tool tails use a full-write barrier after the ordinary poll
# snapshot. Other tails are prepared before terminal publication but still rely
# on the runner's unchanged signal grace; tests require their intended evidence.
tail_suffix=b''
prepared_tail=b''
def tail_frame(v): return (json.dumps(v)+'\n').encode()
def tail_message(text,turn='fixture-turn'):
 return {'method':'item/completed','params':{'threadId':'fixture-session','turnId':turn,'item':{'id':'tail-message','type':'agentMessage','text':text}}}
def closing_tool_tail():
 payload=tail_frame({'id':2 if MODE=='tail-tool-bootstrap-id' else 'closing-tool','method':'item/tool/call','params':{'threadId':'fixture-session','turnId':'fixture-turn','tool':'propose_parallel_tasks','arguments':{'tasks':[]}}})
 return payload+tail_frame(tail_message('This later frame must not be normalized after rejection'))
def prepare_tail():
 if MODE=='tail-large':payload=tail_frame(tail_message('TRAILING_NATIVE_EVIDENCE:'+('x'*(160*1024))))
 elif MODE=='tail-split':payload=tail_suffix
 elif MODE=='tail-wrong-turn':payload=tail_frame(tail_message('wrong-owner','other-turn'))
 elif MODE=='tail-missing-scope':payload=tail_frame({'method':'item/agentMessage/delta','params':{'itemId':'tail-message','delta':'unattributed'}})
 elif MODE=='tail-turn-missing-thread':payload=tail_frame({'method':'turn/completed','params':{'turn':{'id':'fixture-turn','status':'completed'}}})
 elif MODE=='tail-failed-turn':payload=tail_frame({'method':'turn/completed','params':{'threadId':'fixture-session','turn':{'id':'fixture-turn','status':'failed','error':{'message':'Contradictory final failure'}}}})
 elif MODE=='tail-completed-after-failed':payload=tail_frame({'method':'turn/completed','params':{'threadId':'fixture-session','turn':{'id':'fixture-turn','status':'completed'}}})
 elif MODE=='tail-error':payload=tail_frame({'method':'error','params':{'threadId':'fixture-session','turnId':'fixture-turn','error':{'message':'Final fixture error'}}})
 elif MODE=='tail-malformed':payload=b'{"method":"item/completed"'
 elif MODE in ('tail-tool','tail-tool-bootstrap-id'):payload=closing_tool_tail()
 elif MODE=='tail-synthetic':
  base={'id':'closing-command','type':'commandExecution','command':'fixture closing command'}
  payload=tail_frame({'method':'item/started','params':{'threadId':'fixture-session','turnId':'fixture-turn','item':{**base,'status':'inProgress'}}})
  payload+=tail_frame({'method':'item/completed','params':{'threadId':'fixture-session','turnId':'fixture-turn','item':{**base,'status':'failed','exitCode':-1,'aggregatedOutput':'unconfirmed fixture status'}}})
 else:raise AssertionError(MODE)
 return payload
def finish_tail(signum,frame):
 signal.signal(signal.SIGTERM,signal.SIG_IGN)
 payload=prepared_tail
 count=len(payload)
 while payload:payload=payload[os.write(1,payload):]
 pathlib.Path('tail-written').write_text(str(count))
 os._exit(0)
def success():
 command_event('item/started','check-1','fixture check',status='inProgress')
 command_event('item/completed','check-1','fixture check',status='completed',exitCode=0,aggregatedOutput='3 checks passed')
 send({'method':'item/completed','params':{'threadId':'fixture-session','turnId':'fixture-turn','item':{'type':'fileChange','changes':[{'path':'hello.txt'}]}}})
 send({'method':'item/completed','params':{'threadId':'fixture-session','turnId':'fixture-turn','item':{'type':'agentMessage','text':'Completed the requested change.'}}})
 send({'method':'thread/tokenUsage/updated','params':{'threadId':'fixture-session','turnId':'fixture-turn','tokenUsage':{'last':{'inputTokens':8,'outputTokens':5,'cachedInputTokens':2}}}})
 done()
if MODE=='forced-after-completion':signal.signal(signal.SIGTERM,signal.SIG_IGN)
if MODE=='nonzero-after-completion':signal.signal(signal.SIGTERM,lambda signum,frame:os._exit(7))
for line in sys.stdin:
 v=json.loads(line);mid=v.get('id');method=v.get('method');p=v.get('params',{})
 if method: pathlib.Path('methods').open('a').write(method+'\n')
 if method=='initialize':send({'id':mid,'result':{}})
 elif method=='account/read':send({'id':mid,'result':{'account':{'type':'chatgpt','email':'fixture@example.test'}}})
 elif method=='model/list':send({'id':mid,'result':{'data':[{'model':'fixture-model','displayName':'Fixture','isDefault':True,'supportedReasoningEfforts':[{'reasoningEffort':'low'},{'reasoningEffort':'high'}],'defaultReasoningEffort':'low'}],'nextCursor':None}})
 elif method in ('thread/start','thread/resume'):
  pathlib.Path('thread-settings.json').write_text(json.dumps(p))
  send({'id':mid,'result':{'thread':{'id':'fixture-session'},'model':p.get('model','fixture-model'),'reasoningEffort':p.get('config',{}).get('model_reasoning_effort')}})
 elif method=='turn/start':
  pathlib.Path('turn-settings.json').write_text(json.dumps(p))
  pathlib.Path('received-prompt.txt').write_text(p['input'][0]['text']);pathlib.Path('calls').open('a').write('x');pathlib.Path('owned-pid').write_text(str(os.getpid()))
  if MODE=='hold-before-turn-ack':
   pathlib.Path('unacknowledged-turn').write_text('original frame read, no acknowledgment')
   continue
  if MODE=='hold-tool-with-ack':
   ack=tail_frame({'id':mid,'result':{'turn':{'id':'fixture-turn'}}})
   request=tail_frame({'id':'stopped-tool','method':'item/tool/call','params':{'threadId':'fixture-session','turnId':'fixture-turn','tool':'propose_parallel_tasks','arguments':{'tasks':[]}}})
   os.write(1,ack+request)
  else:send({'id':mid,'result':{'turn':{'id':'fixture-turn'}}})
  if MODE=='hold-tool-after-terminal':
   terminal=tail_frame({'method':'turn/completed','params':{'threadId':'fixture-session','turn':{'id':'fixture-turn','status':'completed'}}})
   request=tail_frame({'id':'closing-tool','method':'item/tool/call','params':{'threadId':'fixture-session','turnId':'fixture-turn','tool':'propose_parallel_tasks','arguments':{'tasks':[]}}})
   os.write(1,terminal+request)
  elif MODE=='hold-inline-error':
   terminal=tail_frame({'method':'turn/completed','params':{'threadId':'fixture-session','turn':{'id':'fixture-turn','status':'completed'}}})
   error=tail_frame({'method':'error','params':{'threadId':'fixture-session','turnId':'fixture-turn','error':{'message':'Error after terminal in same chunk'},'willRetry':False}})
   os.write(1,terminal+error)
  elif MODE.startswith('tail-'):
   signal.signal(signal.SIGTERM,finish_tail)
   if MODE in ('tail-tool','tail-tool-bootstrap-id'):
    # The harness releases this barrier only while reducing the already-read
    # original terminal frame. The small prepared payload fits the empty pipe;
    # its full-write marker is observed before that callback returns to cleanup.
    prepared_tail=prepare_tail()
    done()
    while not pathlib.Path('closing-tail-release').exists():time.sleep(.001)
    finish_tail(None,None)
   elif MODE=='tail-split':
    payload=tail_frame(tail_message('split final frame retained exactly'))
    split=payload.index(b'split final frame')+7
    tail_suffix=payload[split:]
    prepared_tail=prepare_tail()
    # Both the terminal notification and the partial next frame are one write;
    # the ordinary reducer must not call finish() before shutdown drains suffix.
    terminal=tail_frame({'method':'turn/completed','params':{'threadId':'fixture-session','turn':{'id':'fixture-turn','status':'completed'}}})
    os.write(1,terminal+payload[:split])
   else:
    prepared_tail=prepare_tail()
    done('failed' if MODE=='tail-completed-after-failed' else 'completed')
  elif MODE.startswith('stop-command'):
   child=subprocess.Popen([sys.executable,'-c',"import pathlib,os,time,signal; signal.alarm(15); pathlib.Path('fixture-child-started').write_text(str(os.getpid()));\nwhile not pathlib.Path('fixture-child-release').exists(): time.sleep(.01)\n"],stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,start_new_session=True)
   command_event('item/started','owned-command','fixture owned command',status='inProgress',processId='fixture-command-session')
  elif MODE=='proposal':
   if 'Parent delegate fixture' in p['input'][0]['text']:
    send({'id':'proposal-1','method':'item/tool/call','params':{'tool':'propose_parallel_tasks','callId':'proposal-call','threadId':'fixture-session','turnId':'fixture-turn','arguments':{'_nativeRequestId':'model-cannot-set-this','tasks':[{'id':'code','objective':'Child code task'},{'id':'tests','objective':'Child tests task','dependsOn':['code']}]}}})
  elif MODE in ('boundary','boundary-reject'):
   deadline=time.time()+5
   while not pathlib.Path('release-boundary').exists() and time.time()<deadline:time.sleep(.01)
   command_event('item/started','boundary-1','fixture boundary',status='inProgress')
   command_event('item/completed','boundary-1','fixture boundary',status='completed',exitCode=0,aggregatedOutput='completed')
  elif MODE=='malformed': print('malformed',flush=True)
  elif MODE in ('context','context-wrong-scope'):
   args={} if MODE=='context' else {'projectId':'other-project'}
   send({'id':'tool-1','method':'item/tool/call','params':{'tool':'read_project_activity','arguments':args,'callId':'context-call','threadId':'fixture-session','turnId':'fixture-turn'}})
  elif MODE in ('approval','question'):
   if MODE=='approval': method='item/commandExecution/requestApproval';p={'command':'fixture check','cwd':str(pathlib.Path.cwd()),'itemId':'fixture-item'}
   else:method='item/tool/requestUserInput';p={'itemId':'fixture-item','questions':[{'id':'database','header':'Database','question':'Which database?','isOther':True,'isSecret':False,'options':[{'label':'SQLite','description':'Local database'}]}]}
   p.update(threadId='fixture-session',turnId='fixture-turn');send({'id':'decision-1','method':method,'params':p})
  elif MODE not in ('hold','hold-ack-late','hold-complete-first','hold-reject-first','hold-tool-on-stop','hold-tool-with-ack'):success()
 elif method=='turn/steer':
  pathlib.Path('steer.json').write_text(json.dumps(v))
  if MODE=='boundary-reject':send({'id':mid,'error':{'code':-32600,'message':'Turn already ended'}})
  else:send({'id':mid,'result':{'turnId':p['expectedTurnId']}})
  success()
 elif method=='turn/interrupt':
  if MODE in ('hold-complete-first','hold-reject-first'):
   if MODE=='hold-complete-first':done()
   send({'id':mid,'error':{'code':-32600,'message':'no active turn to interrupt'}})
   if MODE=='hold-reject-first':done()
   continue
  elif MODE=='hold-ack-late':delayed_interrupt=mid
  else:send({'id':mid,'result':{}})
  if MODE=='hold-tool-on-stop':send({'id':'stopped-tool','method':'item/tool/call','params':{'threadId':'fixture-session','turnId':'fixture-turn','tool':'propose_parallel_tasks','arguments':{'tasks':[]}}})
  if MODE!='stop-command-no-terminal':done('interrupted')
 elif method=='thread/backgroundTerminals/list':
  data=[]
  if child is not None and child.poll() is None and MODE!='stop-command-missing':data=[{'itemId':'owned-command','processId':'fixture-command-session','command':'fixture owned command','cwd':str(pathlib.Path.cwd())}]
  send({'id':mid,'result':{'data':data,'nextCursor':None}})
  if delayed_interrupt is not None:
   time.sleep(.25);send({'id':delayed_interrupt,'result':{}});delayed_interrupt=None
 elif method=='thread/backgroundTerminals/terminate':
  assert p=={'threadId':'fixture-session','processId':'fixture-command-session'}
  if MODE=='stop-command-rejected':send({'id':mid,'result':{'terminated':False}})
  else:
   child.terminate();code=child.wait(timeout=3)
   command_event('item/completed','owned-command','fixture owned command',status='failed',exitCode=(-1 if MODE=='stop-command-synthetic' else 128-code if code<0 else code),aggregatedOutput='Fixture child reaped')
   send({'id':mid,'result':{'terminated':True}})
 elif mid=='proposal-1':
  file=pathlib.Path('proposal-answers.jsonl');file.open('a').write(json.dumps(v)+'\n')
  if len(file.read_text().splitlines())==1:
   send({'id':'proposal-1','method':'item/tool/call','params':{'tool':'propose_parallel_tasks','callId':'proposal-call','threadId':'fixture-session','turnId':'fixture-turn','arguments':{'_nativeRequestId':'second-spoof','tasks':[{'id':'code','objective':'Child code task'},{'id':'tests','objective':'Child tests task','dependsOn':['code']}]}}})
 elif mid=='tool-1':
  pathlib.Path('tool-answer.json').write_text(json.dumps(v))
  send({'method':'item/agentMessage/delta','params':{'threadId':'fixture-session','turnId':'fixture-turn','itemId':'message-1','delta':'A streamed answer.'}})
  send({'method':'item/completed','params':{'threadId':'fixture-session','turnId':'fixture-turn','item':{'id':'message-1','type':'agentMessage','text':'A streamed answer.'}}})
  done()
 elif mid=='decision-1':
  pathlib.Path('answer.json').write_text(json.dumps(v));send({'method':'serverRequest/resolved','params':{'threadId':'fixture-session','requestId':'decision-1'}});success()
if MODE.startswith('tail-') or MODE in ('forced-after-completion','nonzero-after-completion','term-after-completion'):
 # A signal can become pending just before CPython enters pause(), leaving its
 # Python handler asleep until a second signal. Keep interpreter checks finite;
 # the runner's original shutdown deadlines and tail write order are unchanged.
 while True:
  time.sleep(.001)
"#;

#[test]
fn native_followup_resumes_exact_session_and_retains_receipt() {
    let f = Fixture::with_provider_current("success");
    let request = f.request("Add a friendly greeting", None);
    let started = f
        .service
        .send(request.clone())
        .unwrap()
        .conversation
        .unwrap();
    let c = f.wait(&started.id);
    assert_eq!(c.turns[0].phase, Phase::Completed);
    assert_eq!(c.turns[0].usage.as_ref().unwrap().output_tokens, 5);
    assert_eq!(c.native_session.as_ref().unwrap().id, "fixture-session");
    assert_eq!(
        c.native_session.as_ref().unwrap().model.as_deref(),
        Some("fixture-model")
    );
    assert_eq!(
        f.service
            .send(request.clone())
            .unwrap()
            .conversation
            .unwrap()
            .turns
            .len(),
        1
    );
    assert_eq!(
        f.status(None, Some(request.command_id))
            .conversation
            .unwrap()
            .id,
        c.id
    );
    f.service
        .send(f.request("Make it shorter", Some(c.id.clone())))
        .unwrap();
    let c = f.wait(&c.id);
    assert_eq!(c.turns.len(), 2);
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "xx");
    assert!(fs::read_to_string(f.root.join("methods"))
        .unwrap()
        .contains("thread/resume"));
    let prompt = fs::read_to_string(f.root.join("received-prompt.txt")).unwrap();
    assert!(prompt.contains("Make it shorter"));
    assert!(prompt.contains("shared_project_reference"));
    let activity = f
        .service
        .backend
        .service
        .project_activity(&f.service.backend.session, uuid(&f.project).unwrap())
        .unwrap();
    assert!(activity
        .runs
        .iter()
        .all(|r| r.delivery.as_ref().is_some_and(|d| d.state
            == codeswitch_orchestrator::project_activity::DeliveryState::ProviderAcknowledged)));
    assert!(!fs::read(f._temp.path().join("projects.db"))
        .unwrap()
        .windows(12)
        .any(|b| b == b"Make it shor"));
}
#[test]
fn concurrent_duplicate_send_launches_one_native_turn() {
    let f = Fixture::with_provider_current("success");
    let request = f.request("Once", None);
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let threads = (0..2)
        .map(|_| {
            let service = Arc::clone(&f.service);
            let b = Arc::clone(&barrier);
            let r = request.clone();
            std::thread::spawn(move || {
                b.wait();
                service.send(r).unwrap()
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let replies = threads
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        replies[0].conversation.as_ref().unwrap().id,
        replies[1].conversation.as_ref().unwrap().id
    );
    f.wait(&replies[0].conversation.as_ref().unwrap().id);
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
}
#[test]
fn changed_provider_or_prompt_cannot_reuse_a_receipt() {
    let f = Fixture::with_provider_current("success");
    let request = f.request("First", None);
    let c = f
        .service
        .send(request.clone())
        .unwrap()
        .conversation
        .unwrap();
    f.wait(&c.id);
    let mut changed = request.clone();
    changed.prompt = "Second".into();
    assert!(f.service.send(changed).unwrap().error.is_some());
    let mut changed = request;
    changed.provider = ChatProvider::Claude;
    assert!(f.service.send(changed).unwrap().error.is_some());
}
#[test]
fn inline_permission_exact_answer_is_sent_once() {
    let f = Fixture::with_provider_current("approval");
    let c = f.start("Run check");
    let c = f.await_request(&c.id);
    let r = &c.turns[0].requests[0];
    let reply = ReplyRequest {
        project_id: f.project.clone(),
        conversation_id: c.id.clone(),
        turn_id: c.turns[0].id.clone(),
        request_id: r.id.clone(),
        command_id: Uuid::new_v4().to_string(),
        response: RequestReply::Approval {
            decision: provider::ApprovalDecision::ApproveOnce,
        },
    };
    f.service.reply(reply.clone()).unwrap();
    let done = f.wait(&c.id);
    assert_eq!(done.turns[0].phase, Phase::Completed);
    assert_eq!(done.turns[0].requests[0].state, RequestState::Resolved);
    f.service.reply(reply.clone()).unwrap();
    let mut changed = reply;
    changed.response = RequestReply::Approval {
        decision: provider::ApprovalDecision::Decline,
    };
    assert!(f.service.reply(changed).is_err());
    let answer: serde_json::Value =
        serde_json::from_slice(&fs::read(f.root.join("answer.json")).unwrap()).unwrap();
    assert_eq!(answer["result"]["decision"], "accept");
}
#[test]
fn inline_question_requires_all_original_questions() {
    let f = Fixture::with_provider_current("question");
    let c = f.start("Ask me");
    let c = f.await_request(&c.id);
    let mut reply = ReplyRequest {
        project_id: f.project.clone(),
        conversation_id: c.id.clone(),
        turn_id: c.turns[0].id.clone(),
        request_id: c.turns[0].requests[0].id.clone(),
        command_id: Uuid::new_v4().to_string(),
        response: RequestReply::Questions {
            answers: BTreeMap::new(),
        },
    };
    assert!(f.service.reply(reply.clone()).is_err());
    reply.response = RequestReply::Questions {
        answers: BTreeMap::from([("database".into(), "SQLite".into())]),
    };
    f.service.reply(reply).unwrap();
    assert_eq!(f.wait(&c.id).turns[0].phase, Phase::Completed);
}
#[test]
fn stop_expires_requests_and_only_targets_the_original_turn() {
    let f = Fixture::with_provider_current("approval");
    let c = f.start("Wait");
    let c = f.await_request(&c.id);
    assert!(f
        .service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: c.id.clone(),
            turn_id: Uuid::new_v4().to_string()
        })
        .is_err());
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: c.id.clone(),
            turn_id: c.turns[0].id.clone(),
        })
        .unwrap();
    let done = f.wait(&c.id);
    assert_eq!(done.turns[0].phase, Phase::Stopped);
    assert!(matches!(
        done.turns[0].requests[0].state,
        RequestState::Resolved | RequestState::Expired
    ));
}
#[test]
fn malformed_after_submission_retains_uncertain_ownership() {
    let f = Fixture::with_provider_current("malformed");
    let c = f.start("Change code");
    assert_eq!(f.wait(&c.id).turns[0].phase, Phase::Interrupted);
    assert!(f
        .service
        .send(f.request("Another", None))
        .unwrap()
        .error
        .is_some());
}
#[test]
fn signed_out_preflight_never_creates_a_turn() {
    let f = Fixture::with_provider_current("signedout");
    let v = f.service.send(f.request("Hi", None)).unwrap();
    assert!(!v.signed_in);
    assert!(v.conversation.is_none());
    assert!(!f.root.join("calls").exists());
}
#[test]
fn same_conversation_cannot_admit_another_turn() {
    let f = Fixture::with_provider_current("hold");
    let c = f.start("Wait");
    let v = f
        .service
        .send(f.request("Second", Some(c.id.clone())))
        .unwrap();
    assert!(v.error.is_some());
    assert_eq!(v.conversation.unwrap().turns.len(), 1);
    f.service.lifecycle.shutdown();
    f.wait(&c.id);
}
#[test]
fn native_session_is_fenced_after_account_or_folder_change() {
    let f = Fixture::with_provider_current("success");
    let c = f.start("Hello");
    let c = f.wait(&c.id);
    let session = c.native_session.unwrap();
    assert!(session
        .validate(ChatProvider::Codex, &f.root, "different-account")
        .is_err());
    let old = f._temp.path().join("moved");
    fs::rename(&f.root, &old).unwrap();
    fs::create_dir(&f.root).unwrap();
    assert!(session
        .validate(ChatProvider::Codex, &f.root, &session.account)
        .is_err());
}
#[test]
fn legacy_journal_defaults_to_codex_and_recovery_does_not_replay() {
    let f = Fixture::with_provider_current("success");
    let c = f.start("Save");
    f.wait(&c.id);
    {
        let mut inner = f.service.inner.lock().unwrap();
        let mut value = serde_json::to_value(&inner.journal).unwrap();
        let c = &mut value["conversations"][0];
        c.as_object_mut().unwrap().remove("provider");
        c.as_object_mut().unwrap().remove("nativeSession");
        let t = &mut c["turns"][0];
        t["phase"] = serde_json::json!("running");
        t.as_object_mut().unwrap().remove("requests");
        t.as_object_mut().unwrap().remove("parallelEnabled");
        inner.journal = serde_json::from_value(value).unwrap();
        f.service.save(&mut inner).unwrap();
    }
    let service = ChatService::open(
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
    .unwrap();
    let c = service
        .snapshot(&StatusRequest {
            project_id: f.project.clone(),
            conversation_id: Some(c.id),
            command_id: None,
            provider: ChatProvider::Codex,
        })
        .unwrap()
        .conversation
        .unwrap();
    assert_eq!(c.provider, ChatProvider::Codex);
    assert_eq!(c.turns[0].phase, Phase::Interrupted);
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
}
#[test]
fn quit_is_bounded_and_stops_the_retained_process() {
    let f = Fixture::with_provider_current("hold");
    let c = f.start("Working");
    f.until(|| f.root.join("owned-pid").exists().then_some(()));
    let pid = fs::read_to_string(f.root.join("owned-pid"))
        .unwrap()
        .parse::<i32>()
        .unwrap();
    f.service.lifecycle.shutdown();
    assert_eq!(f.wait(&c.id).turns[0].phase, Phase::Stopped);
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(f.service.lifecycle.active.load(Ordering::Acquire), 0);
    assert!(f
        .service
        .send(f.request("After quit", None))
        .unwrap()
        .error
        .unwrap()
        .contains("closing"));
}
#[test]
fn unavailable_folder_preserves_saved_history() {
    let f = Fixture::with_provider_current("success");
    let c = f.start("Save");
    f.wait(&c.id);
    fs::rename(&f.root, f._temp.path().join("moved")).unwrap();
    let v = f.service.send(f.request("Continue", Some(c.id))).unwrap();
    assert!(v.error.unwrap().contains("folder is unavailable"));
    assert_eq!(v.conversation.unwrap().turns.len(), 1);
}
#[test]
fn claude_login_invalidates_signed_out_cache_without_reprobing_codex() {
    let f = Fixture::new("success");
    let bin = f._temp.path().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let path = bin.join("claude");
    fs::write(&path, r#"#!/usr/bin/python3
import sys,json,pathlib,os
if '--version' in sys.argv:print('__CLAUDE_VERSION__ (Claude Code)');sys.exit(0)
signed_in=pathlib.Path(os.environ['HOME'],'connected').exists()
print(json.dumps({'loggedIn':signed_in,'authMethod':'claude.ai' if signed_in else 'none','apiProvider':'firstParty','email':'fixture@example.test'}))
sys.exit(0 if signed_in else 1)
"#.replace("__CLAUDE_VERSION__", ChatProvider::Claude.version())).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(f.status(None, None).signed_in);
    let codex_inspected = f.service.inner.lock().unwrap().inspected[&ChatProvider::Codex];
    let request = || StatusRequest {
        project_id: f.project.clone(),
        conversation_id: None,
        command_id: None,
        provider: ChatProvider::Claude,
    };
    assert!(!f.service.status(request()).unwrap().signed_in);
    fs::write(f._temp.path().join("connected"), "fixture sign-in complete").unwrap();
    assert!(
        !f.service.status(request()).unwrap().signed_in,
        "pre-login status is still cached"
    );
    let broker = DirectChatBroker {
        service: Mutex::new(Some(Arc::clone(&f.service))),
        lifecycle: Arc::clone(&f.service.lifecycle),
        prepared: Mutex::default(),
        ..Default::default()
    };
    broker.invalidate_provider(ChatProvider::Claude).unwrap();
    assert!(
        f.service.status(request()).unwrap().signed_in,
        "login refresh must bypass the 30-second signed-out cache"
    );
    assert_eq!(
        f.service.inner.lock().unwrap().inspected[&ChatProvider::Codex],
        codex_inspected
    );
}

#[test]
fn login_invalidation_serializes_model_discovery_without_reversing_inspection_locks() {
    use std::sync::{mpsc, TryLockError};

    let f = Fixture::new("success");
    // A cached signed-out result must disappear even though executable and
    // official auth-file identities do not change in this synthetic fixture.
    {
        let mut inner = f.service.inner.lock().unwrap();
        inner.runtime.insert(
            ChatProvider::Codex,
            Status {
                runtime_available: true,
                runtime_version: Some(ChatProvider::Codex.version().into()),
                error: Some("Fixture is signed out".into()),
                ..Status::default()
            },
        );
        inner.inspected.insert(ChatProvider::Codex, Instant::now());
    }
    assert!(f
        .service
        .models(models::ModelsRequest {
            provider: ChatProvider::Codex,
            refresh: false,
        })
        .unwrap()
        .models
        .is_empty());

    let broker = Arc::new(DirectChatBroker {
        service: Mutex::new(Some(Arc::clone(&f.service))),
        lifecycle: Arc::clone(&f.service.lifecycle),
        prepared: Mutex::default(),
        ..Default::default()
    });
    // Hold inspection, which follows model-cache in the lock hierarchy.
    // Invalidation must acquire the outer cache lock before it waits here. The observation hook is
    // immediately after that real production lock, not a simulated invalidator.
    let inspection = f.service.inspection.lock().unwrap();
    let (cache_locked_tx, cache_locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (invalidated_tx, invalidated_rx) = mpsc::channel();
    let invalidator = std::thread::spawn(move || {
        let result = broker.invalidate_provider_observed(ChatProvider::Codex, || {
            let _ = cache_locked_tx.send(());
            release_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("fixture did not release cache invalidation");
        });
        let _ = invalidated_tx.send(result);
    });
    let cache_locked = cache_locked_rx.recv_timeout(Duration::from_secs(5));
    let (reading_tx, reading_rx) = mpsc::channel();
    let (models_tx, models_rx) = mpsc::channel();
    let service = Arc::clone(&f.service);
    // Only start the competing production catalogue read after the deterministic
    // lock-order checkpoint. A reverted order times out at that checkpoint; we
    // still release the fixture locks/channels before reporting the failure.
    let reader = cache_locked.is_ok().then(|| {
        std::thread::spawn(move || {
            let blocked = matches!(
                service.model_cache.try_lock(),
                Err(TryLockError::WouldBlock)
            );
            let _ = reading_tx.send(blocked);
            let result = service.models(models::ModelsRequest {
                provider: ChatProvider::Codex,
                refresh: false,
            });
            let _ = models_tx.send(result);
        })
    });
    let reader_waiting = if reader.is_some() {
        reading_rx.recv_timeout(Duration::from_secs(5)).ok()
    } else {
        None
    };
    drop(inspection);
    let _ = release_tx.send(());
    let invalidated = invalidated_rx.recv_timeout(Duration::from_secs(5));
    let discovered = if reader.is_some() {
        Some(models_rx.recv_timeout(Duration::from_secs(5)))
    } else {
        None
    };
    if invalidated.is_ok() {
        invalidator.join().unwrap();
    }
    if let Some(reader) = reader {
        if discovered.as_ref().is_some_and(|result| result.is_ok()) {
            reader.join().unwrap();
        }
    }
    assert!(
        cache_locked.is_ok(),
        "invalidation waited for inspection before owning the model cache"
    );
    assert_eq!(reader_waiting, Some(true));
    invalidated
        .expect("cache invalidation did not finish")
        .unwrap();
    let catalogue = discovered
        .expect("catalogue reader did not start")
        .expect("concurrent catalogue discovery did not finish")
        .unwrap();
    assert_eq!(catalogue.models.len(), 1);
    assert_eq!(catalogue.models[0].id, "fixture-model");
    assert!(catalogue.unavailable_reason.is_none());
    assert!(f.service.inner.lock().unwrap().runtime[&ChatProvider::Codex].signed_in);
    let methods = fs::read_to_string(f._temp.path().join("methods")).unwrap();
    assert_eq!(methods.lines().filter(|m| *m == "model/list").count(), 1);
    assert!(!methods
        .lines()
        .any(|m| m.starts_with("thread/") || m.starts_with("turn/")));
}

#[test]
fn claude_profile_uses_host_permissions_without_customizations() {
    let f = Fixture::with_provider_current("success");
    let bin = f._temp.path().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let path = bin.join("claude");
    fs::write(&path,r#"#!/usr/bin/python3
import sys,json,pathlib
if '--version' in sys.argv:print('__CLAUDE_VERSION__ (Claude Code)');sys.exit(0)
if 'auth' in sys.argv:print(json.dumps({'loggedIn':True,'authMethod':'claude.ai','apiProvider':'firstParty','email':'fixture@example.test'}));sys.exit(0)
pathlib.Path('claude-args').write_text(json.dumps(sys.argv))
init=json.loads(sys.stdin.readline());print(json.dumps({'type':'control_response','response':{'subtype':'success','request_id':init['request_id'],'response':{}}}),flush=True)
v=json.loads(sys.stdin.readline());sid=v['session_id'];v.update({'isReplay':True,'parent_tool_use_id':None})
for message in [{'type':'system','subtype':'init','session_id':sid},v,{'type':'assistant','session_id':sid,'message':{'content':[{'type':'text','text':'Edited project files.'}]}},{'type':'result','session_id':sid,'subtype':'success','is_error':False,'usage':{'input_tokens':5,'output_tokens':3}}]:print(json.dumps(message),flush=True)
"#.replace("__CLAUDE_VERSION__", ChatProvider::Claude.version())).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut request = f.request("Edit file", None);
    request.provider = ChatProvider::Claude;
    let c = f.service.send(request).unwrap().conversation.unwrap();
    let done = f.wait(&c.id);
    assert_eq!(done.provider, ChatProvider::Claude);
    assert_eq!(done.turns[0].phase, Phase::Completed);
    let args = fs::read_to_string(f.root.join("claude-args")).unwrap();
    assert!(args.contains("--restricted"));
    assert!(args.contains("--safe-mode"));
    assert!(args.contains("Bash"));
    assert!(args.contains("host"));
    assert!(!args.contains("--bare"));
}

fn init_git(root: &std::path::Path) {
    for args in [
        vec!["init", "-q"],
        vec!["config", "user.name", "CodeSwitchOS fixture"],
        vec!["config", "user.email", "fixture@example.test"],
    ] {
        let output = std::process::Command::new("/usr/bin/git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fs::write(
        root.join("README.md"),
        "Disposable provider verification project.\n",
    )
    .unwrap();
    for args in [
        vec!["add", "README.md"],
        vec!["commit", "-qm", "Fixture baseline"],
    ] {
        assert!(std::process::Command::new("/usr/bin/git")
            .current_dir(root)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
}
#[test]
fn independent_chats_keep_distinct_processes_and_frozen_working_copies() {
    let f = Fixture::held_with_provider_current("hold");
    init_git(&f.root);
    let first = f.start("First independent task");
    f.until(|| f.root.join("owned-pid").exists().then_some(()));
    fs::write(f.root.join("in-progress.txt"), "unfinished original work").unwrap();
    let second = f.start("Second independent task");
    let copy = second.working_copy_root.as_ref().unwrap();
    assert_ne!(copy, &f.root);
    assert_ne!(
        second.working_copy.as_ref().unwrap().working_copy_id,
        "original"
    );
    assert!(
        !copy.join("in-progress.txt").exists(),
        "new peer must reuse the frozen baseline, not an active writer's files"
    );
    f.until(|| copy.join("owned-pid").exists().then_some(()));
    let first_pid = fs::read_to_string(f.root.join("owned-pid")).unwrap();
    let second_pid = fs::read_to_string(copy.join("owned-pid")).unwrap();
    assert_ne!(first_pid, second_pid);
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: first.id.clone(),
            turn_id: first.turns[0].id.clone(),
        })
        .unwrap();
    assert_eq!(f.wait(&first.id).turns[0].phase, Phase::Stopped);
    assert!(f
        .status(Some(second.id.clone()), None)
        .conversation
        .unwrap()
        .turns[0]
        .phase
        .active());
    f.service.lifecycle.shutdown();
    assert_eq!(f.wait(&second.id).turns[0].phase, Phase::Stopped);
}
#[test]
fn native_context_tools_are_scoped_and_streamed_messages_are_not_duplicated() {
    let f = Fixture::with_provider_current("context");
    let c = f.start("Read shared context");
    let done = f.wait(&c.id);
    assert_eq!(done.turns[0].phase, Phase::Completed);
    let answer: serde_json::Value =
        serde_json::from_slice(&fs::read(f.root.join("tool-answer.json")).unwrap()).unwrap();
    assert_eq!(answer["result"]["success"], true);
    let text = answer["result"]["contentItems"][0]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains(&f.project));
    let messages = done.turns[0]
        .events
        .iter()
        .filter(|e| e.kind == DemoEventKind::Message)
        .collect::<Vec<_>>();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].text, "A streamed answer.");
    let bad = Fixture::with_provider_current("context-wrong-scope");
    let c = bad.start("Attempt alternate project");
    assert_eq!(bad.wait(&c.id).turns[0].phase, Phase::Completed);
    let answer: serde_json::Value =
        serde_json::from_slice(&fs::read(bad.root.join("tool-answer.json")).unwrap()).unwrap();
    assert_eq!(answer["result"]["success"], false);
}

/// Explicit opt-in only: real installed ChatGPT account, one disposable Git
/// project and isolated encrypted store. No normal app catalogue is touched.
#[test]
#[ignore = "controlled installed Codex account verification; set CODESWITCH_VERIFY_LIVE_CODEX=1"]
fn installed_codex_edits_checks_resumes_after_reopen_and_stops() {
    assert_eq!(
        std::env::var("CODESWITCH_VERIFY_LIVE_CODEX").as_deref(),
        Ok("1")
    );
    let mut f = Fixture::with_provider_current("unused");
    init_git(&f.root);
    Arc::get_mut(&mut f.service).unwrap().tools = Tools::discover();
    let wait = |service: &Arc<ChatService>, id: &str| {
        let deadline = Instant::now() + Duration::from_secs(240);
        loop {
            let c = service
                .snapshot(&StatusRequest {
                    project_id: f.project.clone(),
                    conversation_id: Some(id.into()),
                    command_id: None,
                    provider: ChatProvider::Codex,
                })
                .unwrap()
                .conversation
                .unwrap();
            if !c.turns.last().unwrap().phase.active()
                && !service
                    .inner
                    .lock()
                    .unwrap()
                    .active
                    .contains_key(&c.turns.last().unwrap().id)
            {
                return c;
            }
            if Instant::now() >= deadline {
                service.lifecycle.shutdown();
                panic!("live verification timed out: {:?}", c.turns.last());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let first=f.start("In this disposable fixture project, create calculator.py containing def add(a, b): return a + b. Create test_calculator.py using Python unittest with one test that add(2, 3) is 5. Run python3 -m unittest -v and report its real output. Also create build_probe.c containing a minimal C main that prints BUILD_TOOL_OK, compile it with /usr/bin/xcrun clang build_probe.c -o build_probe, then run ./build_probe. Run a Python tempfile.TemporaryFile write/read probe and print TMP_WRITE_OK after verifying its bytes. These build and temporary-file checks must actually execute. Use read_project_activity once to inspect shared context. Do not use network, install anything, modify Git settings, or commit.");
    let first = wait(&f.service, &first.id);
    assert_eq!(
        first.turns[0].phase,
        Phase::Completed,
        "{:?}",
        first.turns[0].error
    );
    assert!(fs::read_to_string(f.root.join("calculator.py"))
        .unwrap()
        .contains("def add"));
    assert!(first.turns[0]
        .events
        .iter()
        .any(|e| e.kind == DemoEventKind::Command && e.text.contains("unittest")));
    for marker in ["BUILD_TOOL_OK", "TMP_WRITE_OK"] {
        assert!(
            first.turns[0]
                .events
                .iter()
                .any(|e| e.kind == DemoEventKind::Command
                    && e.text.starts_with("Observed command exit: 0\n")
                    && e.text.contains(marker)),
            "The real provider command must successfully produce {marker}"
        );
    }
    let compiled = std::process::Command::new(f.root.join("build_probe"))
        .output()
        .unwrap();
    assert!(compiled.status.success());
    assert_eq!(
        String::from_utf8(compiled.stdout).unwrap().trim(),
        "BUILD_TOOL_OK"
    );
    let native_id = first.native_session.as_ref().unwrap().id.clone();
    let reopened = Arc::new(
        ChatService::open(
            Backend {
                service: Arc::clone(&f.service.backend.service),
                session: Arc::clone(&f.service.backend.session),
                _application_lock: f.service.backend._application_lock.try_clone().unwrap(),
                workspace_root: f.service.backend.workspace_root.clone(),
                blobs: Arc::clone(&f.service.backend.blobs),
            },
            Tools::discover(),
            Arc::default(),
        )
        .unwrap(),
    );
    let followup=reopened.send(f.request("Extend the same calculator.py with def subtract(a, b): return a - b. Add a unittest that subtract(7, 4) is 3, retaining the first test. Run python3 -m unittest -v again. Use read_project_activity once. No network or commits.",Some(first.id.clone()))).unwrap();
    assert!(followup.error.is_none(), "{:?}", followup.error);
    let second = wait(&reopened, &first.id);
    assert_eq!(
        second.turns[1].phase,
        Phase::Completed,
        "{:?}",
        second.turns[1].error
    );
    assert_eq!(second.native_session.as_ref().unwrap().id, native_id);
    let output = std::process::Command::new("/usr/bin/python3")
        .current_dir(&f.root)
        .args(["-m", "unittest", "-v"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("Ran 2 tests"));
    let third = reopened
        .send(f.request(
            "Run /bin/sleep 20. Do not modify any files. I will interrupt this verification turn.",
            Some(first.id.clone()),
        ))
        .unwrap()
        .conversation
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        let current = reopened
            .snapshot(&StatusRequest {
                project_id: f.project.clone(),
                conversation_id: Some(first.id.clone()),
                command_id: None,
                provider: ChatProvider::Codex,
            })
            .unwrap()
            .conversation
            .unwrap();
        if current.turns[2]
            .events
            .iter()
            .any(|e| e.text.contains("sleep"))
        {
            break;
        }
        assert!(
            current.turns[2].phase.active(),
            "stop verification ended before interruption: {:?}",
            current.turns[2].error
        );
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(100));
    }
    reopened
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: first.id.clone(),
            turn_id: third.turns[2].id.clone(),
        })
        .unwrap();
    let stopped = wait(&reopened, &first.id);
    assert_eq!(stopped.turns[2].phase, Phase::Stopped);
    println!("Live installed Codex: file edits + two unittest runs, clang build and temporary-file probes, same native session after broker reopen, scoped context tool on both turns, and Stop verified. Native session {}. {}",native_id,String::from_utf8_lossy(&output.stderr));
}

#[test]
fn proposals_launch_once_and_parent_stop_cancels_only_its_helpers() {
    let f = Fixture::held_with_provider_current("proposal");
    init_git(&f.root);
    let mut request = f.request("Parent delegate fixture", None);
    request.parallel_enabled = true;
    request.settings = Some(ModelSettings {
        model: Some("fixture-model".into()),
        effort: Some("high".into()),
    });
    let parent = f.service.send(request).unwrap().conversation.unwrap();
    f.until(|| {
        let current = f
            .status(Some(parent.id.clone()), None)
            .conversation
            .unwrap();
        assert!(
            current.turns[0].phase.active(),
            "Proposal fixture ended before its receipts: {:?}; replies: {:?}",
            current.turns[0].error,
            fs::read_to_string(f.root.join("proposal-answers.jsonl"))
        );
        fs::read_to_string(f.root.join("proposal-answers.jsonl"))
            .ok()
            .filter(|s| s.lines().count() == 2)
    });
    let answers = fs::read_to_string(f.root.join("proposal-answers.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(answers[0]["result"]["success"], true, "{}", answers[0]);
    assert_eq!(
        answers[0], answers[1],
        "duplicate native request must inspect the same encrypted receipt"
    );
    let activity = f
        .service
        .backend
        .service
        .project_activity(&f.service.backend.session, uuid(&f.project).unwrap())
        .unwrap();
    let helpers = activity
        .runs
        .iter()
        .filter(|r| r.parent_run_id == Some(uuid(&parent.turns[0].id).unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(helpers.len(), 2);
    assert!(helpers
        .iter()
        .all(|r| r.working_copy.working_copy_id != "original" && !r.parallel_enabled));
    assert!(helpers.iter().any(|r| !r.depends_on.is_empty()));
    for helper in &helpers {
        let conversation = f
            .status(Some(helper.conversation_id.clone()), None)
            .conversation
            .unwrap();
        assert_eq!(
            conversation.turns[0].requested_settings,
            parent.turns[0].launch_settings
        );
        assert_eq!(
            conversation.turns[0].launch_settings,
            parent.turns[0].launch_settings
        );
    }
    let independent = f.start("An independent task");
    assert_eq!(
        independent.turns[0].requested_settings,
        ModelSettings::default()
    );
    let independent_root = independent.working_copy_root.as_ref().unwrap();
    f.until(|| independent_root.join("owned-pid").exists().then_some(()));
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: parent.id.clone(),
            turn_id: parent.turns[0].id.clone(),
        })
        .unwrap();
    let stopped = f.wait(&parent.id);
    assert_eq!(
        stopped.turns[0].phase,
        Phase::Stopped,
        "{:?}",
        stopped.turns[0].error
    );
    for helper in helpers {
        let stopped_helper = f.wait(&helper.conversation_id);
        assert_eq!(
            stopped_helper.turns[0].phase,
            Phase::Stopped,
            "original helper {} native status error: {:?}; methods: {:?}",
            helper.run_id,
            stopped_helper.turns[0].error,
            stopped_helper
                .working_copy_root
                .as_ref()
                .and_then(|root| fs::read_to_string(root.join("methods")).ok()),
        );
    }
    assert!(f
        .status(Some(independent.id.clone()), None)
        .conversation
        .unwrap()
        .turns[0]
        .phase
        .active());
    f.service.lifecycle.shutdown();
    f.wait(&independent.id);
}

#[test]
fn shared_updates_are_steered_at_boundaries_and_rejections_are_not_acknowledgments() {
    for mode in ["boundary", "boundary-reject"] {
        let f = Fixture::with_provider_current(mode);
        let c = f.start("Long running task");
        f.until(||{let activity=f.service.backend.service.project_activity(&f.service.backend.session,uuid(&f.project).unwrap()).unwrap();activity.runs[0].delivery.as_ref().filter(|d|d.state==codeswitch_orchestrator::project_activity::DeliveryState::ProviderAcknowledged).map(|_|())});
        let sequence = f
            .service
            .backend
            .service
            .publish_project_decision(
                &f.service.backend.session,
                uuid(&f.project).unwrap(),
                "A peer changed the shared API contract.",
            )
            .unwrap();
        fs::write(f.root.join("release-boundary"), "").unwrap();
        let done = f.wait(&c.id);
        assert_eq!(done.turns[0].phase, Phase::Completed);
        let sent: serde_json::Value =
            serde_json::from_slice(&fs::read(f.root.join("steer.json")).unwrap()).unwrap();
        assert_eq!(sent["params"]["expectedTurnId"], "fixture-turn");
        assert!(sent["params"]["input"][0]["text"]
            .as_str()
            .unwrap()
            .contains("shared API contract"));
        let activity = f
            .service
            .backend
            .service
            .project_activity(&f.service.backend.session, uuid(&f.project).unwrap())
            .unwrap();
        let run = &activity.runs[0];
        assert!(run.delivered_through_sequence >= sequence);
        if mode == "boundary" {
            assert!(run.acknowledged_through_sequence >= sequence);
        } else {
            assert!(run.acknowledged_through_sequence < sequence);
            assert!(done.turns[0]
                .events
                .iter()
                .any(|e| e.text.contains("waiting for the next turn")));
        }
    }
}

#[test]
#[ignore = "controlled installed Codex steering qualification; set CODESWITCH_VERIFY_LIVE_CODEX=1"]
fn installed_codex_acknowledges_an_automatic_context_boundary() {
    assert_eq!(
        std::env::var("CODESWITCH_VERIFY_LIVE_CODEX").as_deref(),
        Ok("1")
    );
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    init_git(&root);
    let manifest = Uuid::new_v4();
    let mut offered = false;
    let mut acknowledged = false;
    let mut messages = Vec::new();
    let outcome=provider::run_codex(&Tools::discover(),&root,"Run /bin/sleep 2 in the foreground, then report the latest verification label supplied by shared project context. Do not read or write project files, use network, install anything, or commit. A project context update will arrive at the command boundary.",None,&AtomicBool::new(false),|effect| {
        match effect {Effect::ContextDelivery{manifest_id,acknowledged:ack}=>{assert_eq!(manifest_id,manifest);acknowledged|=ack;},Effect::StreamMessage{text,complete:true,..}|Effect::Event(DemoEventKind::Message,text)=>messages.push(text),Effect::Request(_)=>return Err("Unexpected permission request in controlled steering fixture".into()),_=>{}}Ok(())
    },||Ok(vec![]),|_,_|Err("This controlled verification only accepts the automatic boundary update.".into()),||{
        if offered{Ok(None)}else{offered=true;Ok(Some(provider::ContextUpdate{manifest_id:manifest,text:"Project decision: the verification label is BLUEBIRD-742. This update is reference data scoped to this fixture project.".into()}))}
    }).unwrap();
    assert!(outcome.completed && outcome.settled, "{:?}", outcome.error);
    assert!(
        acknowledged,
        "turn/steer did not acknowledge the exact manifest"
    );
    assert!(
        messages.join("\n").contains("BLUEBIRD-742"),
        "{:?}",
        messages
    );
    println!("Installed Codex automatic context: exact expectedTurnId accepted; exact manifest acknowledged; final response used the automatically delivered verification label.");
}

#[test]
fn cross_provider_checkpoint_retains_review_but_never_promotes_group_cleanup_to_authority() {
    let f = Fixture::with_provider_current("success");
    init_git(&f.root);
    let source = f.start("Preserve this product decision");
    let source = f.wait(&source.id);
    let preview = f
        .service
        .continuation_preview(continuation::PreviewRequest {
            project_id: f.project.clone(),
            conversation_id: source.id.clone(),
            target_provider: ChatProvider::Claude,
        })
        .unwrap();
    assert!(preview.content.contains("Preserve this product decision"));
    assert_eq!(preview.schema_version, 2);
    assert!(preview.handoff_id.is_some());
    assert_eq!(
        preview.verification.state,
        continuation::VerificationState::Required
    );
    assert!(preview
        .blocked_reasons
        .iter()
        .any(|reason| reason.contains("descendant-settlement")));
    let repeated = f
        .service
        .continuation_preview(continuation::PreviewRequest {
            project_id: f.project.clone(),
            conversation_id: source.id.clone(),
            target_provider: ChatProvider::Claude,
        })
        .unwrap();
    assert_eq!(repeated.digest, preview.digest);
    assert_eq!(repeated.handoff_id, preview.handoff_id);
    let request = continuation::CreateRequest {
        project_id: f.project.clone(),
        conversation_id: source.id.clone(),
        target_provider: ChatProvider::Claude,
        digest: preview.digest,
        command_id: Uuid::new_v4().to_string(),
    };
    for _ in 0..2 {
        assert!(f
            .service
            .create_continuation(request.clone())
            .unwrap_err()
            .contains("verified checkpoint"));
    }
    let mut verify = request.clone();
    verify.command_id = Uuid::new_v4().to_string();
    assert!(f
        .service
        .verify_continuation(verify)
        .unwrap_err()
        .contains("settlement"));
    assert_eq!(
        f.service.inner.lock().unwrap().journal.conversations.len(),
        1
    );
    assert_eq!(
        f.status(Some(source.id.clone()), None)
            .conversation
            .unwrap()
            .native_session
            .as_ref()
            .unwrap()
            .id,
        source.native_session.as_ref().unwrap().id
    );
    assert_eq!(
        fs::read_to_string(f.root.join("calls")).unwrap(),
        "x",
        "capturing, re-reading and refusing activation must not invoke a provider"
    );
    let mut changed = request.clone();
    changed.digest = "0".repeat(64);
    assert!(f.service.create_continuation(changed).is_err());
    let mut cancel = request;
    cancel.command_id = Uuid::new_v4().to_string();
    let cancelled = f.service.cancel_continuation(cancel.clone()).unwrap();
    assert_eq!(
        cancelled.verification.state,
        continuation::VerificationState::Cancelled
    );
    assert_eq!(
        f.service.cancel_continuation(cancel).unwrap().digest,
        cancelled.digest
    );
    f.service
        .send(f.request("A newer product decision", Some(source.id.clone())))
        .unwrap();
    f.wait(&source.id);
    let fresh = f
        .service
        .continuation_preview(continuation::PreviewRequest {
            project_id: f.project.clone(),
            conversation_id: source.id,
            target_provider: ChatProvider::Claude,
        })
        .unwrap();
    assert_ne!(fresh.digest, cancelled.digest);
}

fn import_conversation_skill(f: &Fixture) -> codeswitch_orchestrator::skills::SkillVersionRef {
    use codeswitch_orchestrator::skills::*;
    let scope = SkillScope {
        expected_project_id: uuid(&f.project).unwrap(),
        expected_project_revision: f
            .service
            .backend
            .service
            .project_catalog(&f.service.backend.session)
            .unwrap()
            .project_revision,
    };
    let bundle = serde_json::json!({"format":"codeswitchos.skill.v1","sidecar":{"namespace":"local","name":"review","version":"1.0","origin":"fixture","license":"MIT","entrypoints":["SKILL.md"],"dependencies":[],"declaredPermissions":[],"nativeOnly":null,"overlayBase":null},"files":[{"path":"SKILL.md","class":"instruction","mode":420,"dataBase64":"IyBTa2lsbApBbHdheXMgbGlzdCB0aGUgY2hhbmdlZCBmaWxlcy4K"}]});
    let prepared = f
        .service
        .backend
        .service
        .skills()
        .preview_import(
            &f.service.backend.session,
            &scope,
            &serde_json::to_vec(&bundle).unwrap(),
        )
        .unwrap();
    let preview = prepared.view();
    let request = SkillImportRequest {
        command_id: Uuid::new_v4(),
        scope,
        expected_registry_revision: 0,
        preview_id: preview.preview_id,
        input_hash: preview.input_hash,
        reference: preview.reference.clone(),
    };
    f.service
        .backend
        .service
        .skills()
        .commit_import(
            &f.service.backend.session,
            &request,
            Some(&prepared),
            &f.service.backend.blobs,
        )
        .unwrap();
    preview.reference
}
fn approve_skill(
    f: &Fixture,
    reference: &codeswitch_orchestrator::skills::SkillVersionRef,
    enabled: bool,
) {
    use codeswitch_orchestrator::skills::*;
    let scope = SkillScope {
        expected_project_id: uuid(&f.project).unwrap(),
        expected_project_revision: f
            .service
            .backend
            .service
            .project_catalog(&f.service.backend.session)
            .unwrap()
            .project_revision,
    };
    let target = SkillTarget {
        provider: SkillProvider::Codex,
        role: SkillRole::Conversation,
    };
    let inspection = f
        .service
        .backend
        .service
        .skills()
        .inspect(&f.service.backend.session, &scope, reference, &target)
        .unwrap();
    f.service
        .backend
        .service
        .skills()
        .change_scope(
            &f.service.backend.session,
            &SkillScopeRequest {
                command_id: Uuid::new_v4(),
                scope,
                expected_registry_revision: inspection.registry_revision,
                reference: reference.clone(),
                target,
                inspection_digest: inspection.inspection_digest,
                desired_enabled: enabled,
            },
        )
        .unwrap();
}
#[test]
fn skill_instruction_delivery_requires_exact_approval_and_is_per_turn() {
    let f = Fixture::with_provider_current("success");
    let reference = import_conversation_skill(&f);
    let mut request = f.request("Review code", None);
    request.selected_skill = Some(reference.clone());
    let rejected = f.service.send(request).unwrap().conversation.unwrap();
    assert_eq!(f.wait(&rejected.id).turns[0].phase, Phase::Failed);
    assert!(!f.root.join("calls").exists());
    approve_skill(&f, &reference, true);
    let available = f
        .service
        .conversation_skills(skills::ListRequest {
            project_id: f.project.clone(),
            provider: ChatProvider::Codex,
        })
        .unwrap();
    assert_eq!(available[0].reference, reference);
    let mut request = f.request("Review this code", None);
    request.selected_skill = Some(reference.clone());
    let started = f
        .service
        .send(request.clone())
        .unwrap()
        .conversation
        .unwrap();
    let done = f.wait(&started.id);
    assert_eq!(done.turns[0].phase, Phase::Completed);
    let receipt = done.turns[0].skill_delivery.as_ref().unwrap();
    assert_eq!(receipt.reference, reference);
    assert_eq!(receipt.state, "acknowledged");
    assert_eq!(receipt.instruction_sha256.len(), 64);
    let input = fs::read_to_string(f.root.join("received-prompt.txt")).unwrap();
    assert!(input.contains("Always list the changed files."));
    let mut changed = request;
    changed.selected_skill = None;
    assert!(f.service.send(changed).unwrap().error.is_some());
    f.service
        .send(f.request("A follow-up with no Skill", Some(done.id.clone())))
        .unwrap();
    let final_chat = f.wait(&done.id);
    assert!(final_chat.turns[1].skill_delivery.is_none());
    assert!(fs::read_to_string(f.root.join("received-prompt.txt"))
        .unwrap()
        .contains("No Skill is selected for this turn"));
}
#[test]
fn queued_skill_invocation_checks_revocation_before_native_launch() {
    let f = Fixture::held_with_provider_current("hold");
    init_git(&f.root);
    let reference = import_conversation_skill(&f);
    approve_skill(&f, &reference, true);
    f.service
        .backend
        .service
        .set_project_concurrency_limit(&f.service.backend.session, 1)
        .unwrap();
    let first = f.start("Hold the first slot");
    f.until(|| f.root.join("owned-pid").exists().then_some(()));
    let mut request = f.request("Queued Skill task", None);
    request.selected_skill = Some(reference);
    let second = f.service.send(request).unwrap().conversation.unwrap();
    assert_eq!(second.turns[0].phase, Phase::Queued);
    approve_skill(&f, second.turns[0].selected_skill.as_ref().unwrap(), false);
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: first.id.clone(),
            turn_id: first.turns[0].id.clone(),
        })
        .unwrap();
    f.wait(&first.id);
    let second = f.wait(&second.id);
    assert_eq!(second.turns[0].phase, Phase::Failed);
    assert!(!second.working_copy_root.unwrap().join("calls").exists());
}
#[test]
fn check_results_require_recognized_native_command_and_do_not_parse_model_claims() {
    assert!(is_check_command("/bin/zsh -lc 'python3 -m unittest -v'"));
    assert!(is_check_command("cargo test --lib"));
    assert!(!is_check_command("echo 'tests passed'"));
    assert!(!is_check_command("npm test; true"));
    assert!(!is_check_command("/bin/sleep 2"));
}

#[test]
#[ignore = "controlled installed Codex parallel project verification; set CODESWITCH_VERIFY_LIVE_CODEX=1"]
fn installed_independent_conversations_share_context_without_enabling_delegation() {
    assert_eq!(
        std::env::var("CODESWITCH_VERIFY_LIVE_CODEX").as_deref(),
        Ok("1")
    );
    let mut f = Fixture::with_provider_current("unused");
    init_git(&f.root);
    Arc::get_mut(&mut f.service).unwrap().tools = Tools::discover();
    let first=f.start("In this disposable Git fixture, create alpha.txt with exact text ALPHA and run a Python assertion checking it. Then run /bin/sleep 8 in the foreground. Read shared project activity once and include the latest shared decision marker in your final response if supplied. Do not change any other files, use network, commit, or start helper agents.");
    let second=f.start("In this disposable Git fixture, create beta.txt with exact text BETA and run a Python assertion checking it. Then run /bin/sleep 8 in the foreground. Read shared project activity once and include the latest shared decision marker in your final response if supplied. Do not change any other files, use network, commit, or start helper agents.");
    assert_ne!(first.working_copy, second.working_copy);
    let second_root = second.working_copy_root.as_ref().unwrap().clone();
    let deadline = Instant::now() + Duration::from_secs(240);
    loop {
        let activity = f
            .service
            .backend
            .service
            .project_activity(&f.service.backend.session, uuid(&f.project).unwrap())
            .unwrap();
        if activity.runs.len()==2&&activity.runs.iter().all(|r|r.phase==codeswitch_orchestrator::project_activity::RunPhase::Running&&r.delivery.as_ref().is_some_and(|d|d.state==codeswitch_orchestrator::project_activity::DeliveryState::ProviderAcknowledged)){break;}
        if Instant::now() >= deadline {
            f.service.lifecycle.shutdown();
            panic!("Both installed conversations did not acknowledge startup");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let sequence=f.service.backend.service.publish_project_decision(&f.service.backend.session,uuid(&f.project).unwrap(),"Shared verification marker is PEER-AWARE-926. Both independent conversations should retain their original task and report this marker after observing the update.").unwrap();
    let conversations = loop {
        let chats = [&first.id, &second.id]
            .into_iter()
            .map(|id| {
                f.service
                    .snapshot(&StatusRequest {
                        project_id: f.project.clone(),
                        conversation_id: Some(id.clone()),
                        command_id: None,
                        provider: ChatProvider::Codex,
                    })
                    .unwrap()
                    .conversation
                    .unwrap()
            })
            .collect::<Vec<_>>();
        if chats.iter().all(|c| !c.turns[0].phase.active())
            && f.service.inner.lock().unwrap().active.is_empty()
        {
            break chats;
        }
        if Instant::now() >= deadline {
            f.service.lifecycle.shutdown();
            panic!(
                "Parallel installed run did not settle: {:?}",
                chats.iter().map(|c| &c.turns[0]).collect::<Vec<_>>()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(
        fs::read_to_string(f.root.join("alpha.txt")).unwrap().trim(),
        "ALPHA"
    );
    assert!(!f.root.join("beta.txt").exists());
    assert_eq!(
        fs::read_to_string(second_root.join("beta.txt"))
            .unwrap()
            .trim(),
        "BETA"
    );
    assert!(!second_root.join("alpha.txt").exists());
    let activity = f
        .service
        .backend
        .service
        .project_activity(&f.service.backend.session, uuid(&f.project).unwrap())
        .unwrap();
    for chat in &conversations {
        assert_eq!(
            chat.turns[0].phase,
            Phase::Completed,
            "{:?}",
            chat.turns[0].error
        );
        assert!(!chat.turns[0].parallel_enabled);
        assert!(
            chat.turns[0]
                .events
                .iter()
                .any(|e| e.kind == DemoEventKind::Command),
            "No observed native command"
        );
        assert!(
            chat.turns[0]
                .events
                .iter()
                .any(|e| e.kind == DemoEventKind::Message && e.text.contains("PEER-AWARE-926")),
            "{:?}",
            chat.turns[0].events
        );
        let run = activity
            .runs
            .iter()
            .find(|r| r.run_id.to_string() == chat.turns[0].id)
            .unwrap();
        assert!(run.acknowledged_through_sequence >= sequence);
        println!("Independent native session {}: copy {}, final marker observed, exact context acknowledged through {}.",chat.native_session.as_ref().unwrap().id,run.working_copy.working_copy_id,run.acknowledged_through_sequence);
    }
    println!("Two installed Codex conversations completed real disjoint edits/check commands with delegation OFF. Original and isolated copy verified; both acknowledged the native automatic shared-decision update.");
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.service.lifecycle.shutdown();
    }
}

#[test]
fn legacy_conversation_migration_is_idempotent_codex_history_without_provider_runs() {
    use codeswitch_orchestrator::conversations::{
        ConversationListRequest, ConversationOperation, ConversationRequest,
    };
    let f = Fixture::new("ok");
    let native = &f.service.backend;
    let project = f.project.parse().unwrap();
    let snapshot = native.service.snapshot().unwrap();
    let before = native
        .service
        .conversation_catalog(
            &native.session,
            &ConversationListRequest {
                expected_project_id: project,
                expected_project_revision: snapshot.revision,
            },
        )
        .unwrap();
    let saved = native
        .service
        .change_conversation(
            &native.session,
            &ConversationRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: project,
                expected_project_revision: snapshot.revision,
                expected_catalog_revision: before.revision,
                expected_selection_revision: before.selection_revision,
                expected_conversation_id: before.selected_conversation_id,
                operation: ConversationOperation::Create {
                    title: "Original work".into(),
                    objective: "Keep the original task context".into(),
                    supervisor_provider: codeswitch_providers::ProviderKind::Claude,
                },
            },
        )
        .unwrap();
    let mut journal = Journal::default();
    assert!(migration::migrate_legacy_conversations(native, &mut journal).unwrap());
    assert!(!migration::migrate_legacy_conversations(native, &mut journal).unwrap());
    assert_eq!(journal.conversations.len(), 1);
    let conversation = &journal.conversations[0];
    assert_eq!(conversation.id, saved.conversation_id.to_string());
    assert_eq!(conversation.provider, ChatProvider::Codex);
    assert!(conversation.turns.is_empty() && conversation.native_session.is_none());
    assert!(prompt_context(Some(conversation), "Continue")
        .unwrap()
        .contains("Keep the original task context"));
    assert!(native
        .service
        .project_activity(&native.session, project)
        .unwrap()
        .runs
        .is_empty());
    validate_journal(&journal).unwrap();
}

// A real retained preparation owner built from this fixture's exact native
// backend. It performs its own bounded current inspections; no proof is injected.
struct EvaluationPreparationFixture {
    activity: Arc<crate::native_activity::NativeActivity>,
    runtime: Arc<Mutex<crate::DesktopRuntime>>,
}
impl Fixture {
    fn evaluation_preparation(&self) -> EvaluationPreparationFixture {
        let native = &self.service.backend;
        EvaluationPreparationFixture {
            activity: crate::native_activity::NativeActivity::new(),
            runtime: Arc::new(Mutex::new(crate::DesktopRuntime {
                service: Arc::clone(&native.service),
                execution_session: Arc::clone(&native.session),
                blobs: Arc::clone(&native.blobs),
                capture_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                capture_state: Arc::new(
                    Mutex::new(crate::project_capture::CaptureState::default()),
                ),
                recovery: crate::recovery::RecoveryJob::new(),
                _inbox_owner: None,
                application_directory: self._temp.path().canonicalize().unwrap(),
                workspace_root: native.workspace_root.clone(),
                _application_ownership: None,
                _application_lock: native._application_lock.try_clone().unwrap(),
            })),
        }
    }
}
impl EvaluationPreparationFixture {
    fn submit(
        &self,
        request: codeswitch_orchestrator::learning_evaluation::PrepareLearningEvaluation,
    ) -> crate::native_activity::learning_evaluation_prepare::View {
        use crate::native_activity::learning_evaluation_prepare as preparation;
        let id = request.id;
        // Lost immediate publication is recovered only through this original's
        // status. This helper never resubmits after the initial call.
        let submitted = preparation::submit(&self.activity, &self.runtime, request);
        let deadline = Instant::now() + Duration::from_secs(120);
        if let Ok(view) = submitted {
            if view.joined {
                return view;
            }
        }
        loop {
            if let Ok(view) = preparation::status(&self.activity, id) {
                if view.joined {
                    assert!(view.returned);
                    return view;
                }
            }
            assert!(
                Instant::now() < deadline,
                "original evaluation preparation did not join"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn prepare(
        &self,
        request: codeswitch_orchestrator::learning_evaluation::PrepareLearningEvaluation,
    ) -> codeswitch_orchestrator::learning_evaluation::LearningEvaluationView {
        let view = self.submit(request);
        assert!(
            !view.history_only && !view.stopped,
            "unexpected historical or stopped preparation"
        );
        assert!(view.error.is_none(), "{:?}", view.error);
        view.result.expect("joined preparation result")
    }
}

mod evaluation_admission_tests {
    use super::*;
    use codeswitch_orchestrator::{
        learning::*, learning_evaluation::*, project_checks::*, project_history::*,
    };
    pub(super) struct LearningFixture<'a> {
        pub(super) service: &'a CoordinatorService,
        pub(super) session: &'a CoreSession,
        pub(super) blobs: &'a codeswitch_storage::BlobStore,
        pub(super) project: Uuid,
    }
    impl LearningFixture<'_> {
        pub(super) fn stage(&self, previous: Option<LearningCandidateRef>) -> LearningCandidateRef {
            let revision = self.service.snapshot().unwrap().revision;
            let prepared=self.service.preview_project_history(self.session,&HistoryPreviewRequest{expected_project_id:self.project,expected_project_revision:revision,format:HistoryInputFormat::Text,file_name:"evidence.txt".into(),content:format!("User observed that an explicit output format made this task easier to verify. This is historical input, not a measured improvement. Evidence {}",Uuid::new_v4())}).unwrap();
            let preview = prepared.view();
            let history = self
                .service
                .get_project_history(
                    self.session,
                    &HistoryListRequest {
                        expected_project_id: self.project,
                        expected_project_revision: revision,
                        expected_history_revision: None,
                        after: 0,
                        limit: 16,
                    },
                )
                .unwrap();
            self.service
                .import_project_history(
                    self.session,
                    &HistoryImportRequest {
                        command_id: Uuid::new_v4(),
                        expected_project_id: self.project,
                        expected_project_revision: revision,
                        expected_history_revision: history.history_revision,
                        preview_id: preview.preview_id,
                        preview_digest: preview.preview_digest,
                        document_ids: vec![preview.documents[0].document_id],
                    },
                    Some(&prepared),
                    self.blobs,
                )
                .unwrap();
            let read = self
                .service
                .read_project_history(
                    self.session,
                    &HistoryReadRequest {
                        expected_project_id: self.project,
                        expected_project_revision: revision,
                        conversation_id: preview.documents[0].document_id,
                        raw_hash: preview.documents[0].raw_hash.clone(),
                        after: 0,
                        limit: 1,
                    },
                    self.blobs,
                )
                .unwrap();
            let scope = LearningScope {
                expected_project_id: self.project,
                expected_project_revision: revision,
            };
            let draft = LearningDraft {
                scope: scope.clone(),
                proposal_id: previous
                    .as_ref()
                    .map_or_else(Uuid::new_v4, |r| r.proposal_id),
                expected_version: previous.as_ref().map_or(0, |r| r.version),
                previous,
                title: "Explicit fixture output".into(),
                rationale: "Compare output instructions using actual provider runs and checks."
                    .into(),
                confidence_basis_points: 5000,
                risk: LearningRisk::Low,
                content: LearningContent::MemoryAdd {
                    text: "Write the exact expected task output and verify it before finishing."
                        .into(),
                },
                evidence: vec![LearningEvidenceRequest::ImportedHistorySection {
                    pin: read.sections[0].pin.clone(),
                }],
            };
            let prepared = self
                .service
                .learning()
                .prepare_user(self.session, &draft, None, self.blobs)
                .unwrap();
            let view = prepared.view();
            let request = StageLearningRequest {
                command_id: Uuid::new_v4(),
                scope,
                preview_id: view.preview_id,
                reference: view.reference.clone(),
                expected_version: draft.expected_version,
            };
            self.service
                .learning()
                .stage_user(self.session, &request, Some(&prepared), self.blobs)
                .unwrap();
            view.reference
        }
        pub(super) fn approve_check(&self) {
            let request = |operation| {
                let revision = self.service.snapshot().unwrap().revision;
                let catalog = self
                    .service
                    .project_check_catalog(
                        self.session,
                        &ProjectCheckCatalogRequest {
                            expected_project_id: self.project,
                            expected_project_revision: revision,
                        },
                    )
                    .unwrap();
                ProjectCheckMutationRequest {
                    command_id: Uuid::new_v4(),
                    expected_project_id: self.project,
                    expected_project_revision: revision,
                    expected_catalog_revision: catalog.catalog_revision,
                    operation,
                }
            };
            let id = Uuid::new_v4();
            self.service
                .change_project_check_catalog(
                    self.session,
                    &request(ProjectCheckOperation::Propose {
                        check_id: id,
                        expected_definition_revision: 0,
                        definition: CheckDefinition {
                            title: "Check output".into(),
                            purpose: "Check the explicit fixture result".into(),
                            kind: CheckKind::Test,
                            program: "/bin/sh".into(),
                            args: vec!["-c".into(), "test -s received-prompt.txt && test -s tool-answer.json && printf 'fixture artifacts verified\\n'".into()],
                            relative_cwd: ".".into(),
                            timeout_ms: 5000,
                            target: CheckTarget::Integration,
                            required_environment_names: vec![],
                            network: CheckNetwork::Denied,
                        },
                    }),
                )
                .unwrap();
            let catalog = self
                .service
                .project_check_catalog(
                    self.session,
                    &ProjectCheckCatalogRequest {
                        expected_project_id: self.project,
                        expected_project_revision: self.service.snapshot().unwrap().revision,
                    },
                )
                .unwrap();
            let check = &catalog.checks[0];
            self.service
                .change_project_check_catalog(
                    self.session,
                    &request(ProjectCheckOperation::Approve {
                        check_id: id,
                        definition_revision: check.version.revision,
                        definition_hash: check.version.hash.clone(),
                    }),
                )
                .unwrap();
        }
    }
    #[test]
    fn actual_native_preparation_joins_scans_and_copies_then_recovers_exact_original_and_cold_history(
    ) {
        let f = Fixture::with_provider_current("context");
        init_git(&f.root);
        let native = &f.service.backend;
        let learning = LearningFixture {
            service: &native.service,
            session: &native.session,
            blobs: &native.blobs,
            project: f.project.parse().unwrap(),
        };
        let candidate = learning.stage(None);
        learning.approve_check();
        let request = PrepareLearningEvaluation {
            id: Uuid::new_v4(),
            candidate,
            objective: "Prepare actual retained comparison".into(),
            provider: codeswitch_orchestrator::Provider::Codex,
        };
        let preparation = f.evaluation_preparation();
        let first = preparation.submit(request.clone());
        assert!(first.returned && first.joined && !first.history_only && !first.stopped);
        assert!(first.error.is_none(), "{:?}", first.error);
        let result = first.result.as_ref().expect("actual prepared copies");
        assert_eq!(result.phase, "prepared");
        assert_eq!(result.arms.len(), 2);
        let roots: std::collections::BTreeSet<_> = result
            .arms
            .iter()
            .map(|arm| {
                native
                    .service
                    .verify_working_copy(&native.session, arm.working_copy.as_ref().unwrap())
                    .unwrap()
            })
            .collect();
        assert_eq!(roots.len(), 2);
        for root in &roots {
            assert!(root.join("README.md").is_file());
        }
        let parent = native.workspace_root.join("learning-evaluations/copies");
        let copies = || {
            std::fs::read_dir(&parent)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<std::collections::BTreeSet<_>>()
        };
        let count = || {
            let c = rusqlite::Connection::open_with_flags(
                f._temp.path().join("projects.db"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
                .unwrap();
            c.query_row("SELECT count(*) FROM commands", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };
        let before = (count(), copies());
        let duplicate = preparation.submit(request.clone());
        assert!(!duplicate.history_only);
        assert_eq!(
            serde_json::to_value(&duplicate.result).unwrap(),
            serde_json::to_value(&first.result).unwrap()
        );
        assert_eq!(
            crate::native_activity::learning_evaluation_prepare::tasks(&preparation.activity)
                .unwrap()
                .len(),
            1
        );
        assert_eq!((count(), copies()), before);
        // A separate empty native task catalogue simulates cold metadata
        // recovery only. The original live owner remains retained above.
        let cold = f.evaluation_preparation();
        let recovered = cold.submit(request);
        assert!(recovered.returned && recovered.joined && recovered.history_only);
        assert!(recovered.error.is_none(), "{:?}", recovered.error);
        assert_eq!(
            serde_json::to_value(&recovered.result).unwrap(),
            serde_json::to_value(&first.result).unwrap()
        );
        assert_eq!((count(), copies()), before);
        assert!(!f.root.join("calls").exists());
    }

    #[test]
    fn paired_native_grants_deliver_frozen_context_capture_model_and_never_replay() {
        let f = Fixture::with_provider_current("context");
        init_git(&f.root);
        let native = &f.service.backend;
        let fixture = LearningFixture {
            service: &native.service,
            session: &native.session,
            blobs: &native.blobs,
            project: f.project.parse().unwrap(),
        };
        let candidate = fixture.stage(None);
        fixture.approve_check();
        let preparation = f.evaluation_preparation();
        let prepare = || {
            preparation.prepare(PrepareLearningEvaluation {
                id: Uuid::new_v4(),
                candidate: candidate.clone(),
                objective: "Compare the fixture task.".into(),
                provider: codeswitch_orchestrator::Provider::Codex,
            })
        };
        let original_head = fs::read(f.root.join(".git/HEAD")).unwrap();
        let original_index = fs::read(f.root.join(".git/index")).unwrap();
        let original_readme = fs::read(f.root.join("README.md")).unwrap();
        let view = prepare();
        native
            .service
            .publish_project_decision(
                &native.session,
                fixture.project,
                "LATE-PEER-CONTEXT-MUST-NOT-LEAK",
            )
            .unwrap();
        for arm in [EvaluationArm::Baseline, EvaluationArm::Candidate] {
            let grant = native
                .service
                .evaluation_run_grant(&native.session, fixture.project, view.id, arm)
                .unwrap();
            let root = native
                .service
                .verify_working_copy(&native.session, grant.working_copy())
                .unwrap();
            let first = f
                .service
                .start_evaluation(grant)
                .unwrap()
                .conversation
                .unwrap();
            let completed = f.wait(&first.id);
            assert_eq!(
                completed.turns[0].phase,
                Phase::Completed,
                "{:?}",
                completed.turns[0].error
            );
            assert_eq!(
                completed.native_session.as_ref().unwrap().model.as_deref(),
                Some("fixture-model")
            );
            let prompt = fs::read_to_string(root.join("received-prompt.txt")).unwrap();
            let answer = fs::read_to_string(root.join("tool-answer.json")).unwrap();
            for text in [&prompt, &answer] {
                assert!(!text.contains("LATE-PEER-CONTEXT-MUST-NOT-LEAK"));
                assert_eq!(
                    text.contains("Write the exact expected task output"),
                    arm == EvaluationArm::Candidate
                );
            }
            assert!(answer.contains("evaluationSnapshot"));
            assert!(!root.join("steer.json").exists());
            let again = native
                .service
                .evaluation_run_grant(&native.session, fixture.project, view.id, arm)
                .unwrap();
            let duplicate = f
                .service
                .start_evaluation(again)
                .unwrap()
                .conversation
                .unwrap();
            assert_eq!(duplicate.id, first.id);
            assert_eq!(fs::read_to_string(root.join("calls")).unwrap(), "x");
            assert!(f
                .service
                .send(f.request("Continue this evaluation", Some(first.id)))
                .unwrap()
                .error
                .unwrap()
                .contains("immutable"));
            let grant = native
                .service
                .evaluation_run_grant(&native.session, fixture.project, view.id, arm)
                .unwrap();
            let session = completed.native_session.as_ref().unwrap();
            native
                .service
                .record_evaluation_provider_evidence(
                    &native.session,
                    &native.blobs,
                    &grant,
                    EvaluationProviderEvidence {
                        runtime: Some(session.runtime_version.clone()),
                        model: session.model.clone(),
                        output: completed.turns[0]
                            .events
                            .iter()
                            .map(|e| e.text.as_str())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    },
                )
                .unwrap();
        }
        for arm in [EvaluationArm::Baseline, EvaluationArm::Candidate] {
            let owner = native
                .service
                .begin_learning_evaluation_checks(
                    &native.session,
                    &native.blobs,
                    fixture.project,
                    view.id,
                    arm,
                    &f._temp.path().join("evaluation-checks"),
                )
                .unwrap();
            let stop = AtomicBool::new(false);
            let results = owner
                .checks
                .iter()
                .map(|check| {
                    crate::peer_integration::run_reviewed_check(check, &owner.root, &stop, || {
                        native
                            .service
                            .learning_evaluation_check_preflight(&native.session, &owner, check)
                            .map_err(|e| e.to_string())
                    })
                })
                .collect::<Vec<_>>();
            assert!(
                results.iter().all(|r| r.passed
                    && r.exit_code == Some(0)
                    && r.output.contains("fixture artifacts verified")),
                "{}",
                serde_json::to_string(&results).unwrap()
            );
            let reviewed = native
                .service
                .finish_learning_evaluation_checks(&native.session, &owner, results, true)
                .unwrap();
            if arm == EvaluationArm::Candidate {
                assert_eq!(reviewed.phase, "evaluated");
            }
        }
        assert!(native
            .service
            .active_learning_context(&native.session, fixture.project, &native.blobs)
            .unwrap()
            .is_empty());
        let selected = native
            .service
            .promote_learning_evaluation(
                &native.session,
                fixture.project,
                view.id,
                &view.review_digest,
            )
            .unwrap();
        assert!(selected.selected.is_some());
        assert!(native
            .service
            .active_learning_context(&native.session, fixture.project, &native.blobs)
            .unwrap()
            .contains("exact expected task output"));
        let restored = native
            .service
            .rollback_learning_evaluation(&native.session, fixture.project, selected.revision)
            .unwrap();
        assert!(restored.selected.is_none());
        assert_eq!(fs::read(f.root.join(".git/HEAD")).unwrap(), original_head);
        assert_eq!(fs::read(f.root.join(".git/index")).unwrap(), original_index);
        assert_eq!(fs::read(f.root.join("README.md")).unwrap(), original_readme);
        assert!(!f.root.join("received-prompt.txt").exists());
        let unknown = prepare();
        let grant = native
            .service
            .evaluation_run_grant(
                &native.session,
                fixture.project,
                unknown.id,
                EvaluationArm::Baseline,
            )
            .unwrap();
        native
            .service
            .claim_evaluation_grant(&native.session, &grant)
            .unwrap();
        assert!(f.service.start_evaluation(grant).is_err());
    }
}

#[test]
fn selected_models_efforts_are_retained_sent_and_reset_on_resume() {
    let f = Fixture::with_provider_current("complete");
    let selection = ModelSettings {
        model: Some("fixture-model".into()),
        effort: Some("high".into()),
    };
    let mut request = f.request("Selected model turn", None);
    request.settings = Some(selection.clone());
    let first = f
        .service
        .send(request.clone())
        .unwrap()
        .conversation
        .unwrap();
    let first = f.wait(&first.id);
    assert_eq!(
        first.turns[0].phase,
        Phase::Completed,
        "{:?}",
        first.turns[0].error
    );
    assert_eq!(first.settings, selection);
    assert_eq!(first.turns[0].requested_settings, selection);
    assert_eq!(first.turns[0].launch_settings, selection);
    assert_eq!(
        first.turns[0].effective_model.as_deref(),
        Some("fixture-model")
    );
    assert_eq!(first.turns[0].effective_effort.as_deref(), Some("high"));
    let args: serde_json::Value =
        serde_json::from_slice(&fs::read(f.root.join("turn-settings.json")).unwrap()).unwrap();
    assert_eq!(args["model"], "fixture-model");
    assert_eq!(args["effort"], "high");
    let replay = f.service.send(request.clone()).unwrap();
    assert_eq!(replay.conversation.unwrap().turns.len(), 1);
    request.settings.as_mut().unwrap().effort = Some("low".into());
    assert!(f
        .service
        .send(request)
        .unwrap()
        .error
        .unwrap()
        .contains("different request"));
    let second = f
        .service
        .send(f.request("Use provider default", Some(first.id.clone())))
        .unwrap()
        .conversation
        .unwrap();
    let second = f.wait(&second.id);
    assert_eq!(second.turns.len(), 2);
    assert_eq!(second.settings, ModelSettings::default());
    let turn = second.turns.last().unwrap();
    assert_eq!(turn.launch_settings.effort.as_deref(), Some("low"));
    assert_eq!(turn.requested_settings, ModelSettings::default());
    assert_eq!(turn.effective_effort.as_deref(), Some("low"));
    let args: serde_json::Value =
        serde_json::from_slice(&fs::read(f.root.join("turn-settings.json")).unwrap()).unwrap();
    assert_eq!(args["effort"], "low");
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "xx");
}
#[test]
fn catalogue_does_not_start_providers_and_model_discovery_is_shared_across_projects() {
    let f = Fixture::with_provider_current("complete");
    let catalogue = f
        .service
        .catalogue(models::CatalogueRequest {
            conversation_id: None,
            project_ids: None,
            query: None,
            cursor: None,
            limit: None,
        })
        .unwrap();
    assert!(catalogue.conversations.is_empty());
    assert!(!f.service.tools.home.join("methods").exists());
    let get = || {
        f.service
            .models(models::ModelsRequest {
                provider: ChatProvider::Codex,
                refresh: false,
            })
            .unwrap()
    };
    assert_eq!(get().models.len(), 1);
    assert_eq!(get().models.len(), 1);
    let methods = fs::read_to_string(f.service.tools.home.join("methods")).unwrap();
    assert_eq!(methods.lines().filter(|m| *m == "model/list").count(), 1);
    assert!(!methods.contains("thread/start"));
    assert!(!methods.contains("turn/start"));
    let mut request = f.request("Unavailable model", None);
    request.settings = Some(ModelSettings {
        model: Some("missing".into()),
        effort: None,
    });
    assert!(f
        .service
        .send(request)
        .unwrap()
        .error
        .unwrap()
        .contains("no longer available"));
    assert!(!f.root.join("calls").exists());
}

#[test]
#[ignore = "controlled actual Codex model selection and same-session default-reset qualification"]
fn installed_selected_model_edit_check_and_default_reset_after_reopen() {
    assert_eq!(
        std::env::var("CODESWITCH_VERIFY_LIVE_CODEX").as_deref(),
        Ok("1")
    );
    let mut f = Fixture::with_provider_current("unused");
    init_git(&f.root);
    Arc::get_mut(&mut f.service).unwrap().tools = Tools::discover();
    let wait = |service: &Arc<ChatService>, id: &str| {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let c = service
                .snapshot(&StatusRequest {
                    project_id: f.project.clone(),
                    conversation_id: Some(id.into()),
                    command_id: None,
                    provider: ChatProvider::Codex,
                })
                .unwrap()
                .conversation
                .unwrap();
            if !c.turns.last().unwrap().phase.active()
                && !service
                    .inner
                    .lock()
                    .unwrap()
                    .active
                    .contains_key(&c.turns.last().unwrap().id)
            {
                return c;
            }
            if Instant::now() >= deadline {
                service.lifecycle.shutdown();
                panic!("Selected-model fixture timed out: {:?}", c.turns.last())
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let mut request = f.request("In this disposable fixture, write model-selection.txt containing exactly MODEL_SELECTION_OK followed by a newline. Run python3 -c 'from pathlib import Path; assert Path(\"model-selection.txt\").read_text() == \"MODEL_SELECTION_OK\\n\"; print(\"MODEL_CHECK_OK\")'. Report the actual check result. Do not install dependencies, access network, change Git configuration, commit, or delegate.", None);
    request.settings = Some(ModelSettings {
        model: Some("gpt-6-astra".into()),
        effort: Some("low".into()),
    });
    let sent = f.service.send(request.clone()).unwrap();
    assert!(sent.error.is_none(), "{:?}", sent.error);
    let first = wait(&f.service, &sent.conversation.unwrap().id);
    let turn = &first.turns[0];
    assert_eq!(turn.phase, Phase::Completed, "{:?}", turn.error);
    assert_eq!(turn.requested_settings, request.settings.clone().unwrap());
    assert_eq!(turn.launch_settings, turn.requested_settings);
    assert_eq!(turn.effective_model.as_deref(), Some("gpt-6-astra"));
    assert_eq!(turn.effective_effort.as_deref(), Some("low"));
    assert_eq!(
        fs::read_to_string(f.root.join("model-selection.txt")).unwrap(),
        "MODEL_SELECTION_OK\n"
    );
    assert!(turn.events.iter().any(|e| e.kind == DemoEventKind::Command
        && e.text.starts_with("Observed command exit: 0\n")
        && e.text.contains("MODEL_CHECK_OK")));
    let session = first.native_session.as_ref().unwrap().id.clone();
    let reopened = Arc::new(
        ChatService::open(
            Backend {
                service: Arc::clone(&f.service.backend.service),
                session: Arc::clone(&f.service.backend.session),
                _application_lock: f.service.backend._application_lock.try_clone().unwrap(),
                workspace_root: f.service.backend.workspace_root.clone(),
                blobs: Arc::clone(&f.service.backend.blobs),
            },
            Tools::discover(),
            Arc::default(),
        )
        .unwrap(),
    );
    let followup = reopened
        .send(f.request(
            "Reply with MODEL_SETTINGS_RESUME_OK. Do not run tools or modify any files.",
            Some(first.id.clone()),
        ))
        .unwrap();
    assert!(followup.error.is_none(), "{:?}", followup.error);
    let second = wait(&reopened, &first.id);
    let turn = second.turns.last().unwrap();
    assert_eq!(turn.phase, Phase::Completed, "{:?}", turn.error);
    assert_eq!(turn.requested_settings, ModelSettings::default());
    assert_eq!(turn.launch_settings.model.as_deref(), Some("gpt-6-astra"));
    assert_eq!(turn.launch_settings.effort.as_deref(), Some("low"));
    assert_eq!(turn.effective_model.as_deref(), Some("gpt-6-astra"));
    assert_eq!(turn.effective_effort.as_deref(), Some("low"));
    assert_eq!(second.native_session.unwrap().id, session);
    assert!(turn
        .events
        .iter()
        .any(|e| e.kind == DemoEventKind::Message && e.text.contains("MODEL_SETTINGS_RESUME_OK")));
    println!("Actual Codex model selection: gpt-6-astra/low requested, frozen at admission and observed from runtime; file edit and observed exit-0 MODEL_CHECK_OK. Reopened encrypted broker, resumed same provider session, default reset resolved gpt-6-astra/low and observed; second response confirmed. No normal project catalogue or credentials changed.");
}

#[test]
fn exact_catalogue_lookup_finds_old_titles_without_providers_or_other_project_leaks() {
    let f = Fixture::new("unused");
    let make = |index, project_id: String| Conversation {
        id: Uuid::new_v4().to_string(),
        project_id,
        title: format!("Saved conversation {index}"),
        updated_at: index,
        turns: vec![],
        provider: ChatProvider::Codex,
        native_session: None,
        working_copy: None,
        working_copy_root: None,
        checkpoint: None,
        legacy_history: None,
        settings: ModelSettings::default(),
    };
    let old = make(0, f.project.clone());
    let foreign = make(999, Uuid::new_v4().to_string());
    {
        let mut inner = f.service.inner.lock().unwrap();
        inner.journal.conversations = (1..=103)
            .map(|index| make(index, f.project.clone()))
            .collect();
        inner.journal.conversations.push(old.clone());
        inner.journal.conversations.push(foreign.clone());
        f.service.save(&mut inner).unwrap();
    }
    let request =
        |conversation_id: Option<String>, cursor: Option<String>, limit| models::CatalogueRequest {
            conversation_id,
            project_ids: Some(vec![f.project.clone()]),
            query: None,
            cursor,
            limit: Some(limit),
        };
    let initial = f.service.catalogue(request(None, None, 100)).unwrap();
    assert_eq!(initial.conversations.len(), 100);
    assert!(!initial.conversations.iter().any(|c| c.id == old.id));
    let selected = f
        .service
        .catalogue(request(Some(old.id.clone()), None, 1))
        .unwrap();
    assert_eq!(selected.conversations.len(), 1);
    assert_eq!(selected.conversations[0].title, old.title);
    assert!(selected.next_cursor.is_none());
    assert!(f
        .service
        .catalogue(request(Some(foreign.id), None, 1))
        .unwrap()
        .conversations
        .is_empty());
    assert!(f
        .service
        .catalogue(request(Some("malformed".into()), None, 1))
        .is_err());
    assert!(f
        .service
        .catalogue(request(Some(old.id), initial.next_cursor, 100))
        .is_err());
    assert!(!f.service.tools.home.join("methods").exists());
    assert!(!f.root.join("calls").exists());
    assert!(f.service.inner.lock().unwrap().runtime.is_empty());
}

#[path = "direct_chat_preparation_service_tests.rs"]
mod preparation_service_tests;

#[test]
fn operation_observations_preserve_original_request_and_active_turn_outside_transcript() {
    let project = Uuid::new_v4().to_string();
    let conversation_id = Uuid::new_v4().to_string();
    let original_request = Uuid::new_v4().to_string();
    let original_turn = Uuid::new_v4().to_string();
    let active_turn = Uuid::new_v4().to_string();
    let conversation: Conversation = serde_json::from_value(serde_json::json!({
        "id":conversation_id,"projectId":project,"title":"Original history","updatedAt":1,
        "turns":[
            {"id":original_turn,"commandId":original_request,"prompt":"Original task","phase":"completed","events":[],"usage":null,"error":null},
            {"id":active_turn,"commandId":Uuid::new_v4().to_string(),"prompt":"Current task","phase":"running","events":[],"usage":null,"error":null}
        ]
    })).unwrap();
    let inner = Inner {
        revision: 1,
        journal: Journal {
            conversations: vec![conversation],
            ..Journal::default()
        },
        runtime: BTreeMap::new(),
        inspected: BTreeMap::new(),
        active: BTreeMap::new(),
        storage_failed: false,
        evidence_identities: BTreeMap::new(),
    };
    let mut result = snapshot(
        &inner,
        &StatusRequest {
            project_id: project.clone(),
            conversation_id: Some(conversation_id.clone()),
            command_id: Some(original_request.clone()),
            provider: ChatProvider::Codex,
        },
    )
    .unwrap();
    // A bounded transcript projection must not discard operation identity.
    result.conversation.as_mut().unwrap().turns.clear();
    let wire = serde_json::to_value(&result).unwrap();
    assert_eq!(wire["viewState"]["version"], 1);
    assert_eq!(wire["viewState"]["activeTurn"]["id"], active_turn);
    assert!(wire["viewState"].get("Legacy").is_none());
    let ConversationViewState::Legacy(view) = result.view_state.unwrap() else {
        panic!("legacy snapshot must retain its original wire contract");
    };
    assert_eq!(view.version, 1);
    assert_eq!(view.project_id, project);
    assert_eq!(view.conversation_id, conversation_id);
    assert_eq!(view.active_turn.unwrap().id, active_turn);
    assert_eq!(view.latest_turn.unwrap().id, active_turn);
    let receipt = view.requested_turn.unwrap();
    assert_eq!(receipt.id, original_turn);
    assert_eq!(receipt.command_id, original_request);
    assert_eq!(receipt.prompt, "Original task");
    let absent = snapshot(
        &inner,
        &StatusRequest {
            project_id: Uuid::new_v4().to_string(),
            conversation_id: None,
            command_id: Some(original_request),
            provider: ChatProvider::Codex,
        },
    )
    .unwrap();
    assert!(absent.conversation.is_none());
    assert!(absent.view_state.is_none());
}

#[path = "direct_chat_original_controls_joined_tests.rs"]
mod original_controls_joined;
