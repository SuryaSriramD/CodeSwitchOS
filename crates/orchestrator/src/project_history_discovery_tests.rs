//! Real encrypted imports fed by the provider's actual fake-process reader.
//! No capture constructor, provider installation or native execution authority.
use super::*;
use codeswitch_providers::history::{
    capture_codex_history, discover_codex_history_fixture, CapturedProviderHistory,
};
use codeswitch_providers::runner::CommandSpec;
use std::{fs, path::PathBuf};

const SCRIPT: &str = r#"
import json,sys
source,log=sys.argv[1:3]
for line in sys.stdin:
    request=json.loads(line)
    with open(log,'a',encoding='utf8') as output:
        output.write(json.dumps(request)+'\n')
    method=request['method']
    if method=='initialized':
        continue
    if method=='initialize':
        result={'userAgent':'synthetic-history-reader','platformFamily':'unix','platformOs':'macos','codexHome':'synthetic-unopened-home'}
    else:
        with open(source,encoding='utf8') as input:
            thread=json.load(input)
        if method=='thread/list':
            thread['turns']=[]
            result={'data':[thread],'nextCursor':None}
        elif method=='thread/read':
            if request['params']['threadId']!=thread['id']:
                raise RuntimeError('wrong original thread')
            if not request['params']['includeTurns']:
                thread['turns']=[]
            result={'thread':thread}
        else:
            raise RuntimeError('unexpected method')
    print(json.dumps({'id':request['id'],'result':result}),flush=True)
"#;

struct SourceFixture {
    _temp: tempfile::TempDir,
    source: PathBuf,
    log: PathBuf,
    cwd: PathBuf,
    spec: CommandSpec,
}
impl SourceFixture {
    fn new(f: &Fixture, text: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.json");
        let log = temp.path().join("methods.jsonl");
        let script = temp.path().join("reader.py");
        fs::write(&script, SCRIPT).unwrap();
        let cwd = f
            .service
            .project_history_discovery_root(&f.session, &scope(f))
            .unwrap();
        let thread = serde_json::json!({
            "id":"synthetic-original-thread", "cwd":cwd.to_str().unwrap(),
            "cliVersion":"synthetic-source-1", "createdAt":1,"updatedAt":2,
            "preview":"Synthetic selected history", "name":"Original fixture",
            "turns":[{"id":"turn-1","status":"completed","itemsView":"full","items":[
                {"id":"user-1","type":"userMessage","content":[{"type":"text","text":text},{"type":"image","url":"unopened-attachment"}]},
                {"id":"agent-1","type":"agentMessage","text":"Synthetic agent decision: cobalt lamps."},
                {"id":"tool-1","type":"commandExecution","command":"unexecuted historical command"},
                {"id":"reason-1","type":"reasoning","text":"omitted synthetic reasoning"},
                {"id":"other-1","type":"futureUnknownItem","text":"omitted unknown body"}
            ]}]
        });
        fs::write(&source, serde_json::to_vec(&thread).unwrap()).unwrap();
        let spec = CommandSpec {
            program: fs::canonicalize("/usr/bin/python3").unwrap(),
            args: vec![
                "-u".into(),
                script.into_os_string(),
                source.clone().into_os_string(),
                log.clone().into_os_string(),
            ],
            cwd: temp.path().to_path_buf(),
            environment: BTreeMap::new(),
            max_output_bytes: 4 * 1024 * 1024,
        };
        Self {
            _temp: temp,
            source,
            log,
            cwd,
            spec,
        }
    }
    fn capture(&self) -> CapturedProviderHistory {
        let page = discover_codex_history_fixture(&self.spec, &self.cwd, None, false).unwrap();
        assert!(page.runtime().synthetic);
        assert_eq!(page.sources().len(), 1);
        assert_eq!(page.query().cwd, self.cwd.to_str().unwrap());
        capture_codex_history(&page.sources()[0]).unwrap()
    }
    fn methods(&self) -> Vec<String> {
        fs::read_to_string(&self.log)
            .unwrap()
            .lines()
            .map(|line| {
                serde_json::from_str::<serde_json::Value>(line).unwrap()["method"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }
}
fn scope(f: &Fixture) -> HistoryScope {
    HistoryScope {
        expected_project_id: f.project,
        expected_project_revision: f.project_revision(),
    }
}
fn preview(f: &Fixture, source: &SourceFixture) -> PreparedHistoryPreview {
    f.service
        .preview_discovered_project_history(&f.session, &scope(f), source.capture())
        .unwrap()
}
fn receipt_request(f: &Fixture, request: &HistoryImportRequest) -> HistoryReceiptRequest {
    HistoryReceiptRequest {
        project_id: f.project,
        mutation: HistoryMutationRequest::Import(request.clone()),
    }
}
fn exported(f: &Fixture, receipt: &HistoryReceipt) -> HistoryExportView {
    let page = f.list();
    let record = page
        .items
        .iter()
        .find(|item| receipt.conversation_ids.contains(&item.conversation_id))
        .unwrap();
    f.service
        .export_project_history(
            &f.session,
            &HistoryExportRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                records: vec![HistoryExportPin {
                    conversation_id: record.conversation_id,
                    raw_hash: record.raw_hash.clone(),
                }],
            },
            &f.blobs,
        )
        .unwrap()
}
fn portable_preview(f: &Fixture, content: String) -> Result<PreparedHistoryPreview> {
    f.service.preview_project_history(
        &f.session,
        &HistoryPreviewRequest {
            expected_project_id: f.project,
            expected_project_revision: f.project_revision(),
            format: HistoryInputFormat::CodeswitchosHistoryV1,
            file_name: "discovered.codeswitchos.json".into(),
            content,
        },
    )
}

#[test]
fn discovered_preview_preserves_projection_and_coverage_without_persistence_or_context() {
    let f = Fixture::new();
    let source = SourceFixture::new(&f, "Literal historical user text\r\n雪");
    let original = fs::read(&source.source).unwrap();
    let before = f.facts();
    let capture = source.capture();
    let text = capture.projected_text().to_owned();
    let capture_digest = capture.provenance().captured_response_digest.clone();
    let p = f
        .service
        .preview_discovered_project_history(&f.session, &scope(&f), capture)
        .unwrap();
    let view = p.view();
    let document = &view.documents[0];
    let discovery = document.origin.discovery.as_ref().unwrap();
    assert_eq!(p.documents[0].text, text);
    assert_eq!(document.raw_hash, sha(text.as_bytes()));
    assert_eq!(view.container.source_hash, document.raw_hash);
    assert_eq!(discovery.derived_text_hash, document.raw_hash);
    assert_eq!(discovery.captured_response_digest, capture_digest);
    assert_ne!(
        discovery.captured_response_digest,
        discovery.derived_text_hash
    );
    assert_eq!(discovery.coverage, HistoryDiscoveryCoverage::TextProjection);
    assert!(discovery.non_atomic);
    assert_eq!(
        discovery.omission_counts,
        HistoryDiscoveryOmissions {
            tool_items: 1,
            reasoning_items: 1,
            attachment_blocks: 1,
            other_items: 1
        }
    );
    assert!(
        document.origin.provider.is_none()
            && document.origin.runtime_version.is_none()
            && document.origin.native_id.is_none()
    );
    assert!(document.prior_container.is_none());
    assert!(!view.execution_available);
    assert_eq!(view.import_label, HistoryImportLabel::ImportedReadOnly);
    assert_eq!(f.facts(), before);
    assert_eq!(fs::read(&source.source).unwrap(), original);
    assert!(f.list().items.is_empty() && f.list().selection.is_empty());
    assert_eq!(fs::read_dir(f.dir.path().join("blobs")).unwrap().count(), 0);
    assert!(source.methods().iter().all(|m| matches!(
        m.as_str(),
        "initialize" | "initialized" | "thread/list" | "thread/read"
    )));
}

#[test]
fn discovered_import_reopens_reads_searches_and_exports_exact_original_projection() {
    let f = Fixture::new();
    let source = SourceFixture::new(&f, "Original selected cobalt decision\r\nλ");
    let p = preview(&f, &source);
    let exact = p.documents[0].text.clone();
    let origin = p.documents[0].origin.clone();
    let request = f.request(&p);
    let calls = source.methods();
    fs::write(&source.source, b"changed after original capture").unwrap();
    let receipt = f
        .service
        .import_project_history(&f.session, &request, Some(&p), &f.blobs)
        .unwrap();
    assert!(f.list().selection.is_empty());
    assert!(!receipt.execution_available);
    let read = f.read(receipt.conversation_ids[0]);
    assert_eq!(
        read.sections
            .iter()
            .map(|s| s.text.as_str())
            .collect::<String>(),
        exact
    );
    assert_eq!(read.conversation.origin, origin);
    let hits = f
        .service
        .search_project_history(
            &f.session,
            &HistorySearchRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                query: "cobalt".into(),
                limit: 16,
            },
        )
        .unwrap();
    assert!(!hits.hits.is_empty());
    assert_eq!(
        hits.hits[0].conversation.conversation_id,
        receipt.conversation_ids[0]
    );
    let export = exported(&f, &receipt);
    let portable: Portable = serde_json::from_str(&export.content).unwrap();
    assert_eq!(portable.documents[0].text, exact);
    assert_eq!(portable.documents[0].origin, origin);
    let reopened =
        CoordinatorService::new(Store::open(f.dir.path().join("history.db"), &[87; 32]).unwrap());
    let session = reopened.begin_execution_lifecycle().unwrap();
    let saved = reopened
        .get_project_history_receipt(&session, &receipt_request(&f, &request))
        .unwrap()
        .unwrap();
    assert_eq!(saved.source, receipt.source);
    assert_eq!(saved.conversation_ids, receipt.conversation_ids);
    assert_eq!(source.methods(), calls);
}

#[test]
fn discovered_lost_ack_recovers_after_source_and_preview_loss_without_recapture() {
    let f = Fixture::new();
    let source = SourceFixture::new(&f, "Lost reply original");
    let p = preview(&f, &source);
    let request = f.request(&p);
    let calls = source.methods();
    LOST_ACK.set(true);
    assert!(f
        .service
        .import_project_history(&f.session, &request, Some(&p), &f.blobs)
        .is_err());
    drop(p);
    fs::remove_file(&source.source).unwrap();
    let saved = f
        .service
        .get_project_history_receipt(&f.session, &receipt_request(&f, &request))
        .unwrap()
        .unwrap();
    let before = f.facts();
    let retry = f
        .service
        .import_project_history(&f.session, &request, None, &f.blobs)
        .unwrap();
    assert_eq!(retry, saved);
    assert!(retry.duplicate);
    assert_eq!(f.facts(), before);
    assert_eq!(source.methods(), calls);
    let mut changed = request.clone();
    changed.document_ids = vec![Uuid::new_v4()];
    assert!(f
        .service
        .get_project_history_receipt(&f.session, &receipt_request(&f, &changed))
        .is_err());
    f.register("other");
    let historical = f
        .service
        .get_project_history_receipt(&f.session, &receipt_request(&f, &request))
        .unwrap()
        .unwrap();
    assert_eq!(historical, saved);
    assert_eq!(source.methods(), calls);
}

#[test]
fn discovered_commit_failure_requires_original_preview_and_preserves_original_bytes() {
    let f = Fixture::new();
    let source = SourceFixture::new(&f, "Original failed commit");
    let p = preview(&f, &source);
    let request = f.request(&p);
    FAIL_COMMIT.set(true);
    assert!(f
        .service
        .import_project_history(&f.session, &request, Some(&p), &f.blobs)
        .is_err());
    assert!(f.list().items.is_empty());
    assert!(f
        .service
        .get_project_history_receipt(&f.session, &receipt_request(&f, &request))
        .unwrap()
        .is_none());
    assert!(f
        .service
        .import_project_history(&f.session, &request, None, &f.blobs)
        .is_err());
    fs::remove_file(&source.source).unwrap();
    let saved = f
        .service
        .import_project_history(&f.session, &request, Some(&p), &f.blobs)
        .unwrap();
    assert_eq!(
        f.read(saved.conversation_ids[0]).sections[0].text,
        p.documents[0].text
    );
    assert!(f.list().selection.is_empty());
}

#[test]
fn discovered_preview_refuses_wrong_original_query_stale_selection_and_old_core() {
    let f = Fixture::new();
    let source = SourceFixture::new(&f, "Scoped original");
    let capture = source.capture();
    let original_scope = scope(&f);
    let other = f.register("other");
    let other_scope = HistoryScope {
        expected_project_id: other,
        expected_project_revision: f.project_revision(),
    };
    let before = f.facts();
    assert!(f
        .service
        .preview_discovered_project_history(&f.session, &other_scope, capture)
        .is_err());
    assert!(f
        .service
        .project_history_discovery_root(&f.session, &original_scope)
        .is_err());
    assert_eq!(f.facts(), before);
    f.select(f.project);
    let capture = source.capture();
    assert!(f
        .service
        .preview_discovered_project_history(&f.session, &original_scope, capture)
        .is_err());
    let capture = source.capture();
    let current_scope = scope(&f);
    let old = f.session.clone();
    let _new = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .preview_discovered_project_history(&old, &current_scope, capture)
        .is_err());
    assert!(f
        .service
        .project_history_discovery_root(&old, &current_scope)
        .is_err());
}

#[test]
fn discovered_root_is_a_scoped_saved_path_read_without_filesystem_access() {
    let f = Fixture::new();
    let original_scope = scope(&f);
    let expected = fs::canonicalize(f.dir.path().join("one")).unwrap();
    fs::remove_dir(&expected).unwrap();
    let before = f.facts();
    assert_eq!(
        f.service
            .project_history_discovery_root(&f.session, &original_scope)
            .unwrap(),
        expected
    );
    assert_eq!(f.facts(), before);
}

#[test]
fn discovered_portable_roundtrip_preserves_claims_and_new_container_without_auto_selection() {
    let mut f = Fixture::new();
    let source = SourceFixture::new(&f, "Portable historical cobalt");
    let p = preview(&f, &source);
    let request = f.request(&p);
    let saved = f
        .service
        .import_project_history(&f.session, &request, Some(&p), &f.blobs)
        .unwrap();
    let export = exported(&f, &saved);
    let original = f.read(saved.conversation_ids[0]);
    let first_project = f.project;
    f.project = f.register("two");
    let p = portable_preview(&f, export.content.clone()).unwrap();
    assert_eq!(
        p.view().container.source_hash,
        sha(export.content.as_bytes())
    );
    assert_eq!(p.view().documents[0].origin, original.conversation.origin);
    assert_eq!(
        p.view().documents[0].prior_container,
        Some(original.conversation.container)
    );
    let imported = f
        .service
        .import_project_history(&f.session, &f.request(&p), Some(&p), &f.blobs)
        .unwrap();
    assert_eq!(
        f.read(imported.conversation_ids[0]).sections[0].text,
        original.sections[0].text
    );
    assert!(f.list().selection.is_empty());
    assert_ne!(f.project, first_project);
    let p = portable_preview(&f, export.content).unwrap();
    let again = f
        .service
        .import_project_history(&f.session, &f.request(&p), Some(&p), &f.blobs)
        .unwrap();
    assert_eq!(again.conversation_ids, imported.conversation_ids);
    assert_eq!(f.list().total, 1);
}

#[test]
fn discovered_sensitive_projected_text_is_rejected_before_preview_or_storage() {
    let f = Fixture::new();
    let source = SourceFixture::new(
        &f,
        "Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijklmnopqrstuvwxyz012345",
    );
    let capture = source.capture();
    let before = f.facts();
    assert!(f
        .service
        .preview_discovered_project_history(&f.session, &scope(&f), capture)
        .is_err());
    assert_eq!(f.facts(), before);
    assert!(f.list().items.is_empty());
    assert_eq!(fs::read_dir(f.dir.path().join("blobs")).unwrap().count(), 0);
}

#[test]
fn discovered_portable_metadata_is_strict_bounded_and_bound_to_projected_bytes() {
    let f = Fixture::new();
    let source = SourceFixture::new(&f, "Typed metadata");
    let p = preview(&f, &source);
    let request = f.request(&p);
    let saved = f
        .service
        .import_project_history(&f.session, &request, Some(&p), &f.blobs)
        .unwrap();
    let export = exported(&f, &saved);
    let original: serde_json::Value = serde_json::from_str(&export.content).unwrap();
    let before = f.facts();
    for (field, bad) in [
        ("schemaVersion", serde_json::json!(2)),
        ("provider", serde_json::json!("claude")),
        ("nonAtomic", serde_json::json!(false)),
        ("coverage", serde_json::json!("completeTranscript")),
        ("derivedTextHash", serde_json::json!("a".repeat(64))),
        ("capturedResponseDigest", serde_json::json!("bad")),
        ("nativeId", serde_json::json!("x".repeat(257))),
        ("runtimeVersion", serde_json::json!("x".repeat(129))),
        ("resumeAvailable", serde_json::json!(true)),
        (
            "omissionCounts",
            serde_json::json!({"toolItems":65536,"reasoningItems":1,"attachmentBlocks":0,"otherItems":0}),
        ),
    ] {
        let mut value = original.clone();
        value["documents"][0]["origin"]["discovery"][field] = bad;
        assert!(portable_preview(&f, value.to_string()).is_err(), "{field}");
    }
    let mut value = original.clone();
    value["documents"][0]["origin"]["discovery"] = serde_json::Value::Null;
    assert!(portable_preview(&f, value.to_string()).is_err());
    let mut value = original;
    value["documents"][0]["origin"]["discovery"]["nativeId"] = serde_json::json!(
        "Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijklmnopqrstuvwxyz012345"
    );
    assert!(portable_preview(&f, value.to_string()).is_err());
    assert_eq!(f.facts(), before);
}

#[test]
fn legacy_origin_serialization_and_receipt_hashes_keep_discovery_omitted() {
    let f = Fixture::new();
    let p = f.preview("Legacy exact content");
    let origin = &p.documents[0].origin;
    let expected=format!("{{\"sourceFormat\":\"text\",\"fileName\":\"transcript.txt\",\"sourceHash\":\"{}\",\"provider\":null,\"runtimeVersion\":null,\"nativeId\":null}}",sha(b"Legacy exact content"));
    assert_eq!(serde_json::to_string(origin).unwrap(), expected);
    let decoded: HistoryOrigin = serde_json::from_str(&expected).unwrap();
    assert!(decoded.discovery.is_none());
    assert_eq!(serde_json::to_string(&decoded).unwrap(), expected);
    let request = f.request(&p);
    let saved = f
        .service
        .import_project_history(&f.session, &request, Some(&p), &f.blobs)
        .unwrap();
    let proof = f
        .service
        .store
        .load_command_evidence(&key(f.project), &saved.source.command_id)
        .unwrap()
        .unwrap();
    assert!(!proof.projection.to_string().contains("discovery"));
    let head: Head = serde_json::from_value(proof.projection.clone()).unwrap();
    assert_eq!(json(&head).unwrap(), proof.projection);
    assert_eq!(
        f.service
            .get_project_history_receipt(&f.session, &receipt_request(&f, &request))
            .unwrap()
            .unwrap()
            .source,
        saved.source
    );
}
