use super::*;
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_storage::Store;
struct Fixture {
    _dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    blobs: BlobStore,
    scope: SkillScope,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("skills.db"), &[37; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let v = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Skills".into(),
                    root_path: dir.path().to_str().unwrap().into(),
                },
            })
            .unwrap();
        let scope = SkillScope {
            expected_project_id: Uuid::parse_str(&v.project.unwrap().id).unwrap(),
            expected_project_revision: v.revision,
        };
        let blobs = BlobStore::open(dir.path().join("blobs"), &[37; 32]).unwrap();
        Self {
            _dir: dir,
            service,
            session,
            blobs,
            scope,
        }
    }
    fn preview(&self) -> PreparedSkillImport {
        self.service
            .skills()
            .preview_import(&self.session, &self.scope, &portable())
            .unwrap()
    }
    fn request(&self, v: &SkillPreview) -> SkillImportRequest {
        SkillImportRequest {
            command_id: Uuid::new_v4(),
            scope: self.scope.clone(),
            expected_registry_revision: 0,
            preview_id: v.preview_id,
            input_hash: v.input_hash.clone(),
            reference: v.reference.clone(),
        }
    }
}
fn portable() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"format":"codeswitchos.skill.v1","sidecar":{"namespace":"fixture","name":"complete","version":"1","origin":"Synthetic local fixture","license":"MIT","entrypoints":["café/雪.md"],"dependencies":[{"kind":"authenticatedMcp","server":"fixture-server","capabilities":["read"]}],"declaredPermissions":[],"nativeOnly":null,"overlayBase":null},"files":[{"path":"café/雪.md","class":"instruction","mode":420,"dataBase64":"aGVsbG8="},{"path":"asset.bin","class":"asset","mode":384,"dataBase64":"AAE="},{"path":"run.sh","class":"script","mode":493,"dataBase64":"ZXhpdCAw"},{"path":"provider.json","class":"providerMetadata","mode":420,"dataBase64":"e30="},{"path":"reference.md","class":"reference","mode":420,"dataBase64":"cmVm"},{"path":"other.bin","class":"other","mode":420,"dataBase64":"AA=="}]})).unwrap()
}
#[test]
fn one_unused_preview_can_be_replaced_without_reconstructing_it() {
    let f = Fixture::new();
    let mut c = Cache::default();
    let a = c.insert(f.preview()).unwrap();
    let b = c.insert(f.preview()).unwrap();
    assert_ne!(a.preview_id, b.preview_id);
    assert_eq!(c.entry.unwrap().prepared.view().preview_id, b.preview_id);
}
#[test]
fn unresolved_import_cannot_be_evicted_by_new_preview() {
    let f = Fixture::new();
    let mut c = Cache::default();
    let v = c.insert(f.preview()).unwrap();
    let r = f.request(&v);
    c.original(&r).unwrap();
    assert!(c.insert(f.preview()).is_err());
    assert_eq!(c.entry.unwrap().prepared.view(), v);
}
#[test]
fn original_command_cannot_change_revision_hash_scope_or_id() {
    let f = Fixture::new();
    let mut c = Cache::default();
    let v = c.insert(f.preview()).unwrap();
    let r = f.request(&v);
    c.original(&r).unwrap();
    for field in 0..4 {
        let mut changed = r.clone();
        match field {
            0 => changed.expected_registry_revision += 1,
            1 => changed.input_hash = "0".repeat(64),
            2 => changed.scope.expected_project_revision += 1,
            _ => changed.command_id = Uuid::new_v4(),
        };
        assert!(c.original(&changed).is_err());
    }
    assert_eq!(c.entry.unwrap().original, Some(r));
}
#[test]
fn absent_preview_only_reaches_saved_ack_path() {
    let f = Fixture::new();
    let p = f.preview();
    let r = f.request(&p.view());
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &r, None, &f.blobs)
        .is_err());
    let receipt = f
        .service
        .skills()
        .commit_import(&f.session, &r, Some(&p), &f.blobs)
        .unwrap();
    let ack = f
        .service
        .skills()
        .commit_import(&f.session, &r, None, &f.blobs)
        .unwrap();
    assert!(ack.duplicate);
    assert_eq!(receipt.source, ack.source);
}
#[test]
fn only_exact_terminal_original_outcome_allows_preview_replacement() {
    let f = Fixture::new();
    let mut c = Cache::default();
    let v = c.insert(f.preview()).unwrap();
    let r = f.request(&v);
    c.original(&r).unwrap();
    let mut wrong = r.clone();
    wrong.expected_registry_revision += 1;
    c.outcome(&wrong, false);
    assert!(c.insert(f.preview()).is_err());
    c.outcome(&r, false);
    assert!(c.insert(f.preview()).is_ok());
}
#[test]
fn acknowledged_import_releases_only_its_original_preview() {
    let f = Fixture::new();
    let mut c = Cache::default();
    let v = c.insert(f.preview()).unwrap();
    let r = f.request(&v);
    let receipt = f
        .service
        .skills()
        .commit_import(&f.session, &r, c.original(&r).unwrap(), &f.blobs)
        .unwrap();
    let request = SkillReceiptRequest {
        project_id: f.scope.expected_project_id,
        command_id: r.command_id,
        mutation: SkillMutation::Import(r.clone()),
    };
    assert!(checked_receipt(&request, Some(receipt)).unwrap().is_some());
    c.outcome(&r, true);
    assert!(c.entry.is_none());
}
#[test]
fn receipt_lookup_rejects_relabelled_saved_mutation() {
    let f = Fixture::new();
    let p = f.preview();
    let r = f.request(&p.view());
    let receipt = f
        .service
        .skills()
        .commit_import(&f.session, &r, Some(&p), &f.blobs)
        .unwrap();
    let mut changed = r.clone();
    changed.expected_registry_revision = 1;
    let request = SkillReceiptRequest {
        project_id: f.scope.expected_project_id,
        command_id: r.command_id,
        mutation: SkillMutation::Import(changed),
    };
    assert!(checked_receipt(&request, Some(receipt)).is_err());
}
#[test]
fn null_receipt_does_not_accept_mismatched_original_identity() {
    let f = Fixture::new();
    let r = f.request(&f.preview().view());
    let request = SkillReceiptRequest {
        project_id: Uuid::new_v4(),
        command_id: r.command_id,
        mutation: SkillMutation::Import(r),
    };
    assert!(checked_receipt(&request, None).is_err());
}
#[test]
fn original_lane_survives_dropped_waiter_until_worker_finishes() {
    let busy = Arc::new(AtomicBool::new(false));
    let p = Permit::acquire(&busy).unwrap();
    let (start_s, start_r) = std::sync::mpsc::channel();
    let (end_s, end_r) = std::sync::mpsc::channel();
    let (reply_s, reply_r) = std::sync::mpsc::channel::<()>();
    let t = std::thread::spawn(move || {
        let _p = p;
        start_s.send(()).unwrap();
        end_r.recv().unwrap();
        let _ = reply_s.send(());
    });
    start_r.recv().unwrap();
    drop(reply_r);
    assert!(Permit::acquire(&busy).is_err());
    end_s.send(()).unwrap();
    t.join().unwrap();
    assert!(Permit::acquire(&busy).is_ok());
}
#[test]
fn native_save_lane_is_independent_but_single_flight() {
    let b = SkillsBroker::default();
    let _save = Permit::acquire(&b.save_busy).unwrap();
    assert!(Permit::acquire(&b.save_busy).is_err());
    assert!(Permit::acquire(&b.busy).is_ok());
}
#[test]
fn exact_complete_export_uses_shared_exclusive_mode_and_readback() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let p = f.preview();
    let r = f.request(&p.view());
    f.service
        .skills()
        .commit_import(&f.session, &r, Some(&p), &f.blobs)
        .unwrap();
    let export = f
        .service
        .skills()
        .export(&f.session, &f.scope, &r.reference, &f.blobs)
        .unwrap();
    let path = f
        ._dir
        .path()
        .canonicalize()
        .unwrap()
        .join("chosen-skill.json");
    assert_eq!(
        crate::native_export_save::write_new_file(&path, &export.content, &export.content_hash)
            .unwrap(),
        "chosen-skill.json"
    );
    assert_eq!(std::fs::read(&path).unwrap(), export.content.as_bytes());
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let reopened = f
        .service
        .skills()
        .preview_import(&f.session, &f.scope, &std::fs::read(path).unwrap())
        .unwrap();
    assert_eq!(reopened.view().reference, r.reference);
}
#[test]
fn bounded_native_requests_reject_extra_payload() {
    let mut r = Fixture::new().request(&Fixture::new().preview().view());
    r.reference.name = "x".repeat(4097);
    assert!(bounded(&r).is_err());
    assert!(serde_json::from_value::<SkillPreviewRequest>(
        serde_json::json!({"scope":r.scope,"content":"{}","path":"/tmp/arbitrary"})
    )
    .is_err());
}
#[test]
fn real_registry_wire_fixture_preserves_all_classes_and_inspection_semantics() {
    let f = Fixture::new();
    let p = f.preview();
    let preview = p.view();
    let request = f.request(&preview);
    let receipt = f
        .service
        .skills()
        .commit_import(&f.session, &request, Some(&p), &f.blobs)
        .unwrap();
    let page = f
        .service
        .skills()
        .list(&f.session, &f.scope, None, 0, 16)
        .unwrap();
    let target = SkillTarget {
        provider: SkillProvider::Codex,
        role: SkillRole::Worker,
    };
    let inspection = f
        .service
        .skills()
        .inspect(&f.session, &f.scope, &preview.reference, &target)
        .unwrap();
    assert_eq!(preview.files.len(), 6);
    assert!(inspection
        .blockers
        .iter()
        .any(|b| b == "authenticatedMcpUnverified"));
    let wire = serde_json::json!({"scope":f.scope,"portable":String::from_utf8(portable()).unwrap(),"preview":preview,"mutation":{"kind":"import","request":request},"receipt":receipt,"page":page,"inspectionRequest":{"scope":f.scope,"reference":preview.reference,"target":target,"expectedRegistryRevision":1},"inspection":inspection});
    // Optional audit artifact for the actual Rust→renderer contract regression.
    // Tests do not invoke any native picker, Keychain, provider, script or MCP server.
    if let Some(path) = std::env::var_os("CODESWITCH_SKILLS_WIRE_FIXTURE") {
        std::fs::write(path, serde_json::to_vec_pretty(&wire).unwrap()).unwrap();
    }
}

#[test]
fn metadata_serialization_stops_at_cap_without_retaining_a_second_payload() {
    let mut counter = MetadataLimit::default();
    let escaped = "\n".repeat(1024 * 1024);
    assert!(serde_json::to_writer(&mut counter, &escaped).is_err());
    assert!(counter.written <= 4096);
    // The only retained state is the byte count, regardless of input size.
    assert_eq!(
        std::mem::size_of::<MetadataLimit>(),
        std::mem::size_of::<usize>()
    );
    let mut counter = MetadataLimit::default();
    assert!(std::io::Write::write(&mut counter, &[0; 4097]).is_err());
    assert_eq!(counter.written, 0);
}
