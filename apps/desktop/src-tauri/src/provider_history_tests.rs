use super::*;
use codeswitch_orchestrator::{project_history::*, Actor, Command, Operation};
use codeswitch_providers::runner::CommandSpec;
use codeswitch_storage::{BlobStore, Store};
use serde_json::json;

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    service: CoordinatorService,
    session: CoreSession,
    scope: HistoryScope,
    spec: CommandSpec,
}
impl Fixture {
    fn new(preview: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("history.db"), &[73; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let snapshot = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "History source".into(),
                    root_path: dir.path().to_str().unwrap().into(),
                },
            })
            .unwrap();
        let scope = HistoryScope {
            expected_project_id: Uuid::parse_str(&snapshot.project.unwrap().id).unwrap(),
            expected_project_revision: snapshot.revision,
        };
        let thread = json!({"id":"history-one","name":"Saved discussion","preview":preview,"cwd":root,"createdAt":10,"updatedAt":20,"cliVersion":"0.120.0","historyMode":"legacy","ephemeral":false,"status":{"type":"notLoaded"},"source":"cli","modelProvider":"openai","path":"/never/open/this/provider/path","turns":[]});
        let script = r#"import json,sys
t=json.loads(sys.argv[1])
for line in sys.stdin:
    r=json.loads(line); m=r['method']
    if m=='initialized': continue
    if m=='initialize': result={'userAgent':'fixture-history','platformFamily':'unix','platformOs':'macos','codexHome':'/synthetic/not-read'}
    elif m=='thread/list': result={'data':[t],'nextCursor':'same-provider-cursor'}
    elif m=='thread/read':
        result={'thread':dict(t)}
        if r['params'].get('includeTurns'):
            result['thread']['turns']=[{'id':'turn-one','status':'completed','itemsView':'full','error':None,'items':[{'id':'item-one','type':'userMessage','content':[{'type':'text','text':'Native fixture history sentinel'}]},{'id':'item-two','type':'agentMessage','text':'Preserved assistant response'}]}]
    else: raise RuntimeError('Forbidden method')
    print(json.dumps({'id':r['id'],'result':result}),flush=True)
"#;
        let spec = CommandSpec {
            program: "/usr/bin/python3".into(),
            args: vec![
                "-u".into(),
                "-c".into(),
                script.into(),
                thread.to_string().into(),
            ],
            cwd: "/".into(),
            environment: Default::default(),
            max_output_bytes: 4 * 1024 * 1024,
        };
        Self {
            dir,
            root,
            service,
            session,
            scope,
            spec,
        }
    }
    fn owner(&self, archived: bool) -> Owner {
        Owner::new(
            &self.session,
            self.scope.clone(),
            self.root.clone(),
            archived,
        )
    }
    fn page(&self, cursor: Option<&str>, archived: bool) -> DiscoveredHistoryPage {
        history::discover_codex_history_fixture(&self.spec, &self.root, cursor, archived).unwrap()
    }
    fn request(&self, view: &DiscoveryView) -> PreviewRequest {
        PreviewRequest {
            expected_project_id: self.scope.expected_project_id,
            expected_project_revision: self.scope.expected_project_revision,
            discovery_id: view.discovery_id,
            source_id: view.items[0].source_id,
        }
    }
}

#[test]
fn opaque_sources_reject_other_project_revision_core_and_source_handles() {
    let f = Fixture::new("History preview");
    let mut cache = Cache::default();
    let view = cache
        .insert(f.owner(false), f.page(None, false), None)
        .unwrap();
    let request = f.request(&view);
    let root = f.root.clone();
    assert!(cache.source(&f.session, &f.scope, &root, &request).is_ok());
    assert!(cache
        .source(&f.session, &f.scope, &root.join("different"), &request)
        .is_err());
    let mut scope = f.scope.clone();
    scope.expected_project_id = Uuid::new_v4();
    assert!(cache.source(&f.session, &scope, &root, &request).is_err());
    scope = f.scope.clone();
    scope.expected_project_revision += 1;
    assert!(cache.source(&f.session, &scope, &root, &request).is_err());
    let mut wrong = request.clone();
    wrong.source_id = Uuid::new_v4();
    assert!(cache.source(&f.session, &f.scope, &root, &wrong).is_err());
    wrong = request.clone();
    wrong.discovery_id = Uuid::new_v4();
    assert!(cache.source(&f.session, &f.scope, &root, &wrong).is_err());
    let newer = f.service.begin_execution_lifecycle().unwrap();
    assert!(cache.source(&newer, &f.scope, &root, &request).is_err());
}

#[test]
fn cursor_is_opaque_query_bound_and_repeated_provider_cursor_is_rejected() {
    let f = Fixture::new("History preview");
    let mut cache = Cache::default();
    let view = cache
        .insert(f.owner(false), f.page(None, false), None)
        .unwrap();
    let token = view.next_cursor.unwrap();
    assert!(!serde_json::to_string(&view)
        .unwrap()
        .contains("same-provider-cursor"));
    assert!(cache.continuation(&f.owner(true), token).is_err());
    assert!(cache.continuation(&f.owner(false), Uuid::new_v4()).is_err());
    let continuation = cache.continuation(&f.owner(false), token).unwrap();
    assert!(history::discover_codex_history_fixture(
        &f.spec,
        &f.root,
        Some(&continuation.provider_cursor),
        false
    )
    .is_err());
    assert_eq!(cache.pages.len(), 1);
}

#[test]
fn bounded_discovery_evicts_old_handles_without_touching_saved_import_previews() {
    let f = Fixture::new("History preview");
    let mut cache = Cache::default();
    let first = cache
        .insert(f.owner(false), f.page(None, false), None)
        .unwrap();
    for _ in 0..4 {
        cache
            .insert(f.owner(false), f.page(None, false), None)
            .unwrap();
    }
    assert_eq!(cache.pages.len(), 4);
    assert!(cache
        .source(&f.session, &f.scope, &f.root.clone(), &f.request(&first))
        .is_err());
    assert!(cache
        .continuation(&f.owner(false), first.next_cursor.unwrap())
        .is_err());
}

#[test]
fn sensitive_list_metadata_never_reaches_renderer_or_retained_cache() {
    let f = Fixture::new("OPENAI_API_KEY=sk-fixture-sensitive-token1234567890");
    let mut cache = Cache::default();
    assert!(cache
        .insert(f.owner(false), f.page(None, false), None)
        .is_err());
    assert!(cache.pages.is_empty());
}

#[test]
fn actual_discovery_capture_preview_import_reads_exact_text_without_auto_context() {
    let f = Fixture::new("History preview");
    let mut cache = Cache::default();
    let discovery = cache
        .insert(f.owner(false), f.page(None, false), None)
        .unwrap();
    let request = f.request(&discovery);
    let root = f
        .service
        .project_history_discovery_root(&f.session, &f.scope)
        .unwrap();
    let source = cache.source(&f.session, &f.scope, &root, &request).unwrap();
    let capture = history::capture_codex_history(&source).unwrap();
    let expected = capture.projected_text().to_owned();
    let prepared = f
        .service
        .preview_discovered_project_history(&f.session, &f.scope, capture)
        .unwrap();
    let broker = HistoryBroker::default();
    let preview = broker.retain_discovered_preview(prepared).unwrap();
    let list_request = HistoryListRequest {
        expected_project_id: f.scope.expected_project_id,
        expected_project_revision: f.scope.expected_project_revision,
        expected_history_revision: None,
        after: 0,
        limit: 16,
    };
    assert_eq!(
        f.service
            .get_project_history(&f.session, &list_request)
            .unwrap()
            .total,
        0
    );
    let import = HistoryImportRequest {
        command_id: Uuid::new_v4(),
        expected_project_id: f.scope.expected_project_id,
        expected_project_revision: f.scope.expected_project_revision,
        expected_history_revision: 0,
        preview_id: preview.preview_id,
        preview_digest: preview.preview_digest.clone(),
        document_ids: preview.documents.iter().map(|d| d.document_id).collect(),
    };
    let blobs = BlobStore::open(f.dir.path().join("blobs"), &[73; 32]).unwrap();
    let receipt = broker
        .import_for_discovery_test(&f.service, &f.session, &blobs, &import)
        .unwrap();
    let page = f
        .service
        .get_project_history(&f.session, &list_request)
        .unwrap();
    assert_eq!(page.total, 1);
    assert!(page.selection.is_empty());
    assert!(!page.execution_available);
    let read_request = HistoryReadRequest {
        expected_project_id: f.scope.expected_project_id,
        expected_project_revision: f.scope.expected_project_revision,
        conversation_id: page.items[0].conversation_id,
        raw_hash: page.items[0].raw_hash.clone(),
        after: 0,
        limit: 16,
    };
    let read = f
        .service
        .read_project_history(&f.session, &read_request, &blobs)
        .unwrap();
    assert_eq!(
        read.sections
            .iter()
            .map(|s| s.text.as_str())
            .collect::<String>(),
        expected
    );
    let duplicate = f
        .service
        .import_project_history(&f.session, &import, None, &blobs)
        .unwrap();
    assert!(duplicate.duplicate);
    let wire = json!({"discoveryRequest":{"expectedProjectId":f.scope.expected_project_id,"expectedProjectRevision":f.scope.expected_project_revision,"archived":false,"cursor":null},"discovery":discovery,"previewRequest":request,"preview":{"discoveryId":request.discovery_id,"sourceId":request.source_id,"preview":preview},"importRequest":import,"receipt":receipt,"listRequest":list_request,"page":page,"readRequest":read_request,"read":read});
    if let Some(path) = std::env::var_os("CODESWITCH_PROVIDER_HISTORY_WIRE_OUTPUT") {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        file.write_all(serde_json::to_string_pretty(&wire).unwrap().as_bytes())
            .unwrap();
    }
}

#[test]
fn native_read_permit_is_held_until_original_operation_finishes() {
    let broker = ProviderHistoryBroker::default();
    let permit = Permit::acquire(&broker.busy).unwrap();
    assert!(Permit::acquire(&broker.busy).is_err());
    drop(permit);
    assert!(Permit::acquire(&broker.busy).is_ok());
}

#[test]
fn pagination_refuses_changed_runtime_binding_before_retaining_another_page() {
    let mut f = Fixture::new("History preview");
    let mut cache = Cache::default();
    let view = cache
        .insert(f.owner(false), f.page(None, false), None)
        .unwrap();
    let continuation = cache
        .continuation(&f.owner(false), view.next_cursor.unwrap())
        .unwrap();
    f.spec.args.push("different fixture configuration".into());
    assert!(cache
        .insert(f.owner(false), f.page(None, false), Some(continuation))
        .is_err());
    assert_eq!(cache.pages.len(), 1);
}
