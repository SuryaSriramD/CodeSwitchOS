use super::*;
use crate::runner::CommandSpec;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    time::{Duration, Instant},
};

const SCRIPT: &str = r##"#!/usr/bin/python3
import json, os, sys, time
scenario=os.environ.get('SCENARIO','legacy')
cwd=os.environ['QUERY_CWD']
mode='paginated' if scenario.startswith('pages') else 'legacy'
def base():
    return {'id':'source-1','name':'Saved thread','preview':'Hello','cwd':cwd,'createdAt':1,'updatedAt':2,'cliVersion':'0.153.4','historyMode':mode,'turns':[], 'path':'/must/not/open/private-provider-file'}
def message(i=1):
    return {'id':'item-'+str(i),'type':'userMessage','content':[{'type':'text','text':'BOM \ufeff and CRLF\r\n🙂'}]}
def turn(items=None):
    return {'id':'turn-1','status':'completed','itemsView':'full','items':[message(),{'id':'item-2','type':'agentMessage','text':'Reply'}] if items is None else items}
def emit(value):
    print(json.dumps(value,ensure_ascii=False),flush=True)
reads=0
for line in sys.stdin:
    req=json.loads(line)
    with open(os.environ['TRACE'],'a') as f: f.write(json.dumps(req)+'\n')
    method=req['method']; params=req.get('params',{})
    if method=='initialized': continue
    if method=='initialize':
        assert params['capabilities']['experimentalApi'] is True
        if scenario=='passive': emit({'method':'configWarning','params':{'summary':'fixture warning','path':'/never/open','details':'private guidance'}})
        emit({'id':req['id'],'result':{'userAgent':'fixture','platformFamily':'unix','platformOs':'fixture','codexHome':'/never/open'}}); continue
    if scenario=='request':
        emit({'id':'server-approval','method':'item/commandExecution/requestApproval','params':{'token':'do-not-echo'}}); continue
    if scenario=='wrong-id': emit({'id':999,'result':{}}); continue
    if scenario=='both': emit({'id':req['id'],'result':{},'error':{}}); continue
    if scenario=='duplicate-key': print('{"id":%s,"id":%s,"result":{}}'%(req['id'],req['id']),flush=True); continue
    if scenario=='truncated': sys.stdout.write('{"id":');sys.stdout.flush();sys.exit(0)
    if scenario=='oversized': sys.stdout.write('x'*(1024*1024+1));sys.stdout.flush();continue
    if scenario=='message-cap':
        for i in range(257): emit({'id':req['id'],'result':{}})
        continue
    if scenario=='error': emit({'id':req['id'],'error':{'message':'Bearer fixture-token-must-not-escape'}}); continue
    if method=='thread/list':
        assert params['useStateDbOnly'] is True
        assert params['limit']==16 and params['cwd']==cwd
        item=base()
        if scenario=='wrong-cwd': item['cwd']='/other-project'
        if scenario=='control-title': item['name']='bad\x00name'
        if scenario=='over-title': item['name']='x'*513
        items=[item,item] if scenario=='duplicate-source' else [item]
        if scenario=='too-many': items=[dict(item,id='id-'+str(i)) for i in range(17)]
        emit({'id':req['id'],'result':{'data':items,'nextCursor':'same' if scenario=='list-cycle' else None}})
    elif method=='thread/read':
        assert params['threadId']=='source-1'
        reads+=1; t=base()
        if scenario=='drift' and reads>=3: t['updatedAt']=3
        if scenario=='empty': t['turns']=[]
        elif params['includeTurns']:
            t['turns']=[turn()]
            if scenario=='summary-only': t['turns'][0]['itemsView']='summary'
            invalid_views={'items-view-null':None,'items-view-number':7,'items-view-object':{},'items-view-array':[],'items-view-bool':True}
            if scenario in invalid_views: t['turns'][0]['itemsView']=invalid_views[scenario]
            if scenario=='items-view-omitted': del t['turns'][0]['itemsView']
            if scenario=='duplicate-item': t['turns']=[turn([message(),message()])]
            if scenario=='omissions': t['turns']=[turn([message(),{'id':'reason','type':'reasoning','content':['hidden']},{'id':'tool','type':'commandExecution','command':'must-not-execute'},{'id':'other','type':'futureThing','data':'not-persisted'},{'id':'media','type':'userMessage','content':[{'type':'localImage','path':'/never/open'}]}])]
            if scenario=='unsafe-text': t['turns'][0]['items'][0]['content'][0]['text']='bad\x00text'
        emit({'id':req['id'],'result':{'thread':t}})
    elif method=='thread/turns/list':
        assert params['itemsView']=='notLoaded' and params['sortDirection']=='asc'
        t=turn([]);t['itemsView']='notLoaded'
        emit({'id':req['id'],'result':{'data':[t],'nextCursor':None}})
    elif method=='thread/items/list':
        assert params['sortDirection']=='asc'
        c=params.get('cursor')
        rows=[{'turnId':'turn-1','item':message()}] if c is None else [{'turnId':'turn-1','item':{'id':'item-2','type':'agentMessage','text':'Reply'}}]
        if scenario=='pages-foreign': rows[0]['turnId']='other-turn'
        if scenario=='pages-duplicate': rows[0]['item']=message()
        next_cursor='next' if c is None or scenario=='pages-cycle' else None
        emit({'id':req['id'],'result':{'data':rows,'nextCursor':next_cursor}})
    else: raise AssertionError('unexpected method '+method)
    if scenario=='duplicate-response': emit({'id':req['id'],'result':{}})
if scenario=='late-response': emit({'id':9000,'result':{}})
if scenario=='late-request': emit({'id':'late','method':'account/chatgptAuthTokens/refresh','params':{}})
if scenario=='nonzero': sys.exit(2)
"##;
struct Fixture {
    _root: tempfile::TempDir,
    spec: CommandSpec,
    trace: PathBuf,
}
impl Fixture {
    fn new(scenario: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().canonicalize().unwrap();
        let program = directory.join("history-fixture");
        fs::write(&program, SCRIPT).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let trace = directory.join("trace.jsonl");
        let environment = BTreeMap::from([
            ("SCENARIO".into(), scenario.into()),
            ("QUERY_CWD".into(), "/selected/project".into()),
            ("TRACE".into(), trace.clone().into_os_string()),
        ]);
        Self {
            _root: root,
            spec: CommandSpec {
                program,
                args: vec![],
                cwd: directory,
                environment,
                max_output_bytes: HISTORY_STREAM_LIMIT,
            },
            trace,
        }
    }
    fn discover(&self) -> Result<DiscoveredHistoryPage> {
        transport::discover(
            query(Path::new("/selected/project"), false)?,
            None,
            Some(&self.spec),
        )
    }
    fn calls(&self) -> Vec<Value> {
        fs::read_to_string(&self.trace)
            .unwrap_or_default()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }
}
fn expect_error<T>(result: Result<T>, expected: HistoryReadError) {
    assert!(
        matches!(result,Err(e) if e==expected),
        "expected {expected:?}"
    );
}

#[test]
fn history_legacy_fake_process_captures_exact_projection_without_mutation_methods() {
    let f = Fixture::new("legacy");
    let page = f.discover().unwrap();
    assert!(page.runtime().synthetic);
    assert!(page.next_cursor().is_none());
    let capture = capture_codex_history(&page.sources()[0]).unwrap();
    assert_eq!(capture.cwd(), "/selected/project");
    assert_eq!(capture.projected_text(),"[User; turn=\"turn-1\"; item=\"item-1\"]\nBOM \u{feff} and CRLF\r\n🙂\n\n[Assistant; turn=\"turn-1\"; item=\"item-2\"]\nReply\n\n");
    assert_eq!(
        capture.provenance().derived_text_hash,
        hash(capture.projected_text().as_bytes())
    );
    assert!(capture.provenance().non_atomic);
    assert_eq!(
        capture.provenance().omission_counts,
        HistoryOmissionCounts::default()
    );
    let methods = f
        .calls()
        .iter()
        .map(|v| v["method"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        methods,
        [
            "initialize",
            "initialized",
            "thread/list",
            "initialize",
            "initialized",
            "thread/read",
            "thread/read",
            "thread/read"
        ]
    );
    let old = crate::codex_initialize(0, "fixture");
    assert_eq!(old["params"]["capabilities"]["experimentalApi"], false);
}
#[test]
fn history_paginated_fake_process_exhausts_full_items_and_binds_response_digest() {
    let f = Fixture::new("pages");
    let p = f.discover().unwrap();
    let c = capture_codex_history(&p.sources()[0]).unwrap();
    assert!(c.projected_text().contains("Reply"));
    let calls = f.calls();
    let reads = calls
        .iter()
        .filter(|v| v["method"] == "thread/read")
        .collect::<Vec<_>>();
    assert_eq!(reads.len(), 2);
    assert!(reads.iter().all(|v| v["params"]["includeTurns"] == false));
    assert_eq!(
        calls
            .iter()
            .filter(|v| v["method"] == "thread/items/list")
            .count(),
        2
    );
    let again = capture_codex_history(&p.sources()[0]).unwrap();
    assert_eq!(c.provenance(), again.provenance());
    let legacy = Fixture::new("legacy");
    let lp = legacy.discover().unwrap();
    let lc = capture_codex_history(&lp.sources()[0]).unwrap();
    assert_eq!(c.projected_text(), lc.projected_text());
    assert_ne!(
        c.provenance().captured_response_digest,
        lc.provenance().captured_response_digest
    );
}
#[test]
fn history_omissions_are_explicit_and_never_execute_or_open_payload_paths() {
    let f = Fixture::new("omissions");
    let p = f.discover().unwrap();
    let c = capture_codex_history(&p.sources()[0]).unwrap();
    assert_eq!(
        c.provenance().omission_counts,
        HistoryOmissionCounts {
            tool_items: 1,
            reasoning_items: 1,
            attachment_blocks: 1,
            other_items: 1
        }
    );
    for absent in ["hidden", "must-not-execute", "not-persisted", "/never/open"] {
        assert!(!c.projected_text().contains(absent));
    }
    assert!(f
        .calls()
        .iter()
        .all(|v| v["method"].as_str().unwrap().starts_with("thread/")
            || matches!(v["method"].as_str(), Some("initialize" | "initialized"))));
}
#[test]
fn history_changed_selected_metadata_rejects_capture() {
    let f = Fixture::new("drift");
    let p = f.discover().unwrap();
    expect_error(
        capture_codex_history(&p.sources()[0]),
        HistoryReadError::SourceChanged,
    );
}
#[test]
fn history_changed_executable_identity_refuses_capture_without_new_process() {
    let f = Fixture::new("legacy");
    let p = f.discover().unwrap();
    let before = f.calls().len();
    fs::set_permissions(&f.spec.program, fs::Permissions::from_mode(0o500)).unwrap();
    expect_error(
        capture_codex_history(&p.sources()[0]),
        HistoryReadError::RuntimeChanged,
    );
    assert_eq!(f.calls().len(), before);
}
#[test]
fn history_query_binding_changes_for_explicit_archived_filter_and_runtime() {
    let f = Fixture::new("legacy");
    let p = f.discover().unwrap();
    let a = transport::discover(
        query(Path::new("/selected/project"), true).unwrap(),
        None,
        Some(&f.spec),
    )
    .unwrap();
    assert_ne!(p.binding_digest(), a.binding_digest());
    assert!(a.sources()[0].summary().archived);
    let other = Fixture::new("legacy");
    let q = other.discover().unwrap();
    assert_ne!(p.binding_digest(), q.binding_digest());
}
#[test]
fn history_listing_rejects_wrong_project_duplicate_ids_and_output_bounds() {
    for (scenario, error) in [
        ("wrong-cwd", HistoryReadError::SourceChanged),
        ("duplicate-source", HistoryReadError::InvalidResponse),
        ("too-many", HistoryReadError::InvalidResponse),
        ("control-title", HistoryReadError::InvalidResponse),
        ("over-title", HistoryReadError::InvalidResponse),
    ] {
        expect_error(Fixture::new(scenario).discover(), error);
    }
}
#[test]
fn history_listing_refuses_nonprogressing_original_cursor() {
    let f = Fixture::new("list-cycle");
    expect_error(
        transport::discover(
            query(Path::new("/selected/project"), false).unwrap(),
            Some("same"),
            Some(&f.spec),
        ),
        HistoryReadError::InvalidResponse,
    );
}
#[test]
fn history_capture_rejects_incomplete_summary_duplicate_items_and_empty_projection() {
    for scenario in [
        "summary-only",
        "duplicate-item",
        "unsafe-text",
        "items-view-null",
        "items-view-number",
        "items-view-object",
        "items-view-array",
        "items-view-bool",
    ] {
        let f = Fixture::new(scenario);
        let p = f.discover().unwrap();
        expect_error(
            capture_codex_history(&p.sources()[0]),
            HistoryReadError::InvalidResponse,
        );
    }
    // Omission alone retains the schema's legacy full-view default.
    let f = Fixture::new("items-view-omitted");
    let p = f.discover().unwrap();
    assert!(capture_codex_history(&p.sources()[0])
        .unwrap()
        .projected_text()
        .contains("Reply"));
    let f = Fixture::new("empty");
    let p = f.discover().unwrap();
    expect_error(
        capture_codex_history(&p.sources()[0]),
        HistoryReadError::EmptyProjection,
    );
}
#[test]
fn history_paginated_capture_rejects_cursor_loops_duplicates_and_foreign_turns() {
    for (scenario, error) in [
        ("pages-cycle", HistoryReadError::InvalidResponse),
        ("pages-duplicate", HistoryReadError::InvalidResponse),
        ("pages-foreign", HistoryReadError::SourceChanged),
    ] {
        let f = Fixture::new(scenario);
        let p = f.discover().unwrap();
        expect_error(capture_codex_history(&p.sources()[0]), error);
    }
}
#[test]
fn history_protocol_failures_never_echo_raw_errors_or_answer_provider_requests() {
    for (scenario, error) in [
        ("request", HistoryReadError::RequestRejected),
        ("wrong-id", HistoryReadError::ResponseMismatch),
        ("both", HistoryReadError::InvalidResponse),
        ("duplicate-key", HistoryReadError::InvalidResponse),
        ("truncated", HistoryReadError::InvalidResponse),
        ("error", HistoryReadError::RequestRejected),
    ] {
        let f = Fixture::new(scenario);
        expect_error(f.discover(), error);
        assert!(!error.to_string().contains("fixture-token"));
        assert!(f.calls().iter().all(|v| v.get("method").is_some()));
    }
}
#[test]
fn history_success_requires_eof_without_late_request_response_or_nonzero_exit() {
    for (scenario, error) in [
        ("late-response", HistoryReadError::ResponseMismatch),
        ("late-request", HistoryReadError::RequestRejected),
        ("nonzero", HistoryReadError::CleanupFailed),
        ("duplicate-response", HistoryReadError::ResponseMismatch),
    ] {
        expect_error(Fixture::new(scenario).discover(), error);
    }
}
#[test]
fn history_source_identity_cannot_be_substituted_even_inside_trusted_module() {
    let f = Fixture::new("legacy");
    let mut p = f.discover().unwrap();
    p.sources[0].summary.native_id = "substitute".into();
    expect_error(
        capture_codex_history(&p.sources()[0]),
        HistoryReadError::SourceChanged,
    );
}
#[test]
fn history_invalid_query_and_cursor_are_rejected_before_child_creation() {
    for path in [
        "relative",
        "/selected/../project",
        "/selected/./project",
        "/selected/project/",
        "/selected/project/.",
        "/selected//project",
    ] {
        expect_error(
            query(Path::new(path), false),
            HistoryReadError::InvalidInput,
        );
    }
    for cursor in ["", "x\0", &"x".repeat(4097)] {
        expect_error(
            protocol::validate_cursor(Some(cursor)),
            HistoryReadError::InvalidInput,
        );
    }
}
#[test]
fn history_strict_json_rejects_duplicate_nested_keys_deep_and_nonobject_frames() {
    for bytes in [
        br#"{"id":1,"result":{"a":1,"a":2}}"#.as_slice(),
        br#"{"id":1,"result":{},"error":{},"error":{}}"#,
        br#"[]"#,
        br#"{"a":NaN}"#,
    ] {
        expect_error(protocol::parse(bytes), HistoryReadError::InvalidResponse);
    }
    let deep = format!("{{\"a\":{}0{}}}", "[".repeat(50), "]".repeat(50));
    expect_error(
        protocol::parse(deep.as_bytes()),
        HistoryReadError::InvalidResponse,
    );
}
#[test]
fn history_projection_cap_is_checked_before_appending_and_preserves_prior_text() {
    let mut p = protocol::Projection::default();
    p.item(
        &json!({"id":"one","type":"agentMessage","text":"kept"}),
        "turn",
    )
    .unwrap();
    let before = p.text.clone();
    expect_error(
        p.item(
            &json!({"id":"two","type":"agentMessage","text":"x".repeat(HISTORY_TEXT_LIMIT)}),
            "turn",
        ),
        HistoryReadError::OutputLimit,
    );
    assert_eq!(p.text, before);
}
#[test]
fn history_frame_stream_message_and_original_deadline_limits_fail_closed() {
    expect_error(
        Fixture::new("oversized").discover(),
        HistoryReadError::InvalidResponse,
    );
    // Direct same receiver bounds avoid a timing-dependent 257-frame pipe race.
    transport::test_receiver_limits();
}
#[test]
fn history_canonical_response_digest_ignores_object_key_insertion_order_only() {
    let a = protocol::parse(br#"{"z":1,"a":[{"y":2,"x":3}]}"#).unwrap();
    let b = protocol::parse(br#"{"a":[{"x":3,"y":2}],"z":1}"#).unwrap();
    assert_eq!(digest(&a).unwrap(), digest(&b).unwrap());
    assert_ne!(
        digest(&a).unwrap(),
        digest(&json!({"a":[{"x":3,"y":3}],"z":1})).unwrap()
    );
}
#[test]
fn history_fixture_deadline_refusal_does_not_create_an_owner() {
    let f = Fixture::new("legacy");
    expect_error(
        transport::test_expired_launch(&f.spec, Instant::now() - Duration::from_millis(1)),
        HistoryReadError::TimedOut,
    );
    assert!(f.calls().is_empty());
}

#[test]
fn history_known_passive_startup_notices_are_discarded_without_authority() {
    let f = Fixture::new("passive");
    let page = f.discover().unwrap();
    let capture = capture_codex_history(&page.sources()[0]).unwrap();
    assert!(!capture.projected_text().contains("guidance"));
    for method in ["configWarning", "deprecationNotice"] {
        assert_eq!(
            protocol::passive_notification(&json!({"method":method,"params":{"summary":"safe"}})),
            Ok(true)
        );
        assert_eq!(
            protocol::passive_notification(
                &json!({"method":method,"id":1,"params":{"summary":"safe"}})
            ),
            Ok(false)
        );
    }
    assert_eq!(
        protocol::passive_notification(
            &json!({"method":"account/updated","params":{"authMode":"chatgpt"}})
        ),
        Ok(false)
    );
}
#[test]
fn history_runtime_version_accepts_only_the_existing_stable_numeric_grammar() {
    transport::test_version_grammar();
}
