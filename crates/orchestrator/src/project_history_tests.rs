use super::*;
use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
use std::cell::{Cell, RefCell};
thread_local! {static LOST_ACK:Cell<bool>=const{Cell::new(false)};static FAIL_COMMIT:Cell<bool>=const{Cell::new(false)};static OLD:RefCell<Option<Option<(u64,Uuid)>>>=const{RefCell::new(None)};}
pub(super) fn after_commit() -> Result<()> {
    if LOST_ACK.replace(false) {
        Err(Error::Persistence("synthetic lost acknowledgment".into()))
    } else {
        Ok(())
    }
}
pub(super) fn before_commit() -> Result<()> {
    if FAIL_COMMIT.replace(false) {
        Err(Error::Persistence("synthetic unavailable commit".into()))
    } else {
        Ok(())
    }
}
pub(super) fn projection_read(
    store: &Store,
    project: Uuid,
    p: Option<codeswitch_storage::Projection>,
) -> Result<Option<codeswitch_storage::Projection>> {
    match OLD.with_borrow(|v| *v) {
        None => Ok(p),
        Some(None) => Ok(None),
        Some(Some((revision, id))) => {
            let e = store
                .load_command_evidence(&key(project), &command_key(project, id))
                .map_err(persist)?
                .unwrap();
            Ok(Some(codeswitch_storage::Projection {
                revision,
                value: e.projection,
            }))
        }
    }
}
struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    blobs: BlobStore,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("history.db"), &[87; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[87; 32]).unwrap();
        let mut f = Self {
            dir,
            service,
            session,
            blobs,
            project: Uuid::nil(),
        };
        f.project = f.register("one");
        f
    }
    fn register(&self, name: &str) -> Uuid {
        let root = self.dir.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let c = self.service.project_catalog(&self.session).unwrap();
        self.service
            .open_project_fixture(
                &self.session,
                &OpenProjectRequest {
                    command_id: Uuid::new_v4().to_string(),
                    expected_project_id: c.selected_project_id,
                    expected_project_revision: c.project_revision,
                    expected_catalog_revision: c.revision,
                    operation: ProjectOpenOperation::Register {
                        name: name.into(),
                        root_path: root.to_str().unwrap().into(),
                    },
                },
            )
            .unwrap()
            .project_id
    }
    fn select(&self, id: Uuid) {
        let c = self.service.project_catalog(&self.session).unwrap();
        self.service
            .open_project_fixture(
                &self.session,
                &OpenProjectRequest {
                    command_id: Uuid::new_v4().to_string(),
                    expected_project_id: c.selected_project_id,
                    expected_project_revision: c.project_revision,
                    expected_catalog_revision: c.revision,
                    operation: ProjectOpenOperation::Select { project_id: id },
                },
            )
            .unwrap();
    }
    fn project_revision(&self) -> u64 {
        self.service
            .project_catalog(&self.session)
            .unwrap()
            .project_revision
    }
    fn list(&self) -> HistoryPage {
        self.service
            .get_project_history(
                &self.session,
                &HistoryListRequest {
                    expected_project_id: self.project,
                    expected_project_revision: self.project_revision(),
                    expected_history_revision: None,
                    after: 0,
                    limit: 16,
                },
            )
            .unwrap()
    }
    fn preview(&self, text: &str) -> PreparedHistoryPreview {
        self.service
            .preview_project_history(
                &self.session,
                &HistoryPreviewRequest {
                    expected_project_id: self.project,
                    expected_project_revision: self.project_revision(),
                    format: HistoryInputFormat::Text,
                    file_name: "transcript.txt".into(),
                    content: text.into(),
                },
            )
            .unwrap()
    }
    fn request(&self, p: &PreparedHistoryPreview) -> HistoryImportRequest {
        let v = p.view();
        HistoryImportRequest {
            command_id: Uuid::new_v4(),
            expected_project_id: self.project,
            expected_project_revision: self.project_revision(),
            expected_history_revision: self.list().history_revision,
            preview_id: v.preview_id,
            preview_digest: v.preview_digest,
            document_ids: v.documents.iter().map(|d| d.document_id).collect(),
        }
    }
    fn import(&self, text: &str) -> (HistoryImportRequest, HistoryReceipt) {
        let p = self.preview(text);
        let r = self.request(&p);
        let saved = self
            .service
            .import_project_history(&self.session, &r, Some(&p), &self.blobs)
            .unwrap();
        (r, saved)
    }
    fn read(&self, id: Uuid) -> HistoryReadView {
        let head = read_head(&self.service.store, self.project)
            .unwrap()
            .unwrap();
        let r = &head.head.records[&id];
        self.service
            .read_project_history(
                &self.session,
                &HistoryReadRequest {
                    expected_project_id: self.project,
                    expected_project_revision: self.project_revision(),
                    conversation_id: id,
                    raw_hash: r.blob.hash.clone(),
                    after: 0,
                    limit: 16,
                },
                &self.blobs,
            )
            .unwrap()
    }
    fn selection(&self, pins: Vec<HistoryPin>) -> HistorySelectionRequest {
        let v = self.list();
        HistorySelectionRequest {
            command_id: Uuid::new_v4(),
            expected_project_id: self.project,
            expected_project_revision: self.project_revision(),
            expected_history_revision: v.history_revision,
            expected_selection_revision: v.selection_revision,
            pins,
        }
    }
    fn context(&self, max_bytes: usize, excluded_pins: Vec<HistoryPin>) -> HistoryContextView {
        self.service
            .preview_project_history_context(
                &self.session,
                &HistoryContextRequest {
                    expected_project_id: self.project,
                    expected_project_revision: self.project_revision(),
                    expected_selection_revision: self.list().selection_revision,
                    max_bytes,
                    excluded_pins,
                },
                &self.blobs,
            )
            .unwrap()
    }
    fn approve(&self) {
        use crate::plan_desktop::*;
        use codeswitch_providers::ProviderKind;
        let created = self
            .service
            .create_production_team(
                &self.session,
                &CreateProductionTeamRequest {
                    command_id: Uuid::new_v4().to_string(),
                    expected_project_id: self.project,
                    expected_selection_revision: 0,
                    objective: "Review imported project decisions".into(),
                    supervisor_provider: ProviderKind::Codex,
                },
            )
            .unwrap();
        let sel = created.selection.as_ref().unwrap();
        let selection = ProductionSelectionRequest {
            expected_project_id: self.project,
            expected_selection_revision: sel.revision,
            expected_team_id: sel.team_id,
        };
        let draft = self
            .service
            .save_production_draft(
                &self.session,
                &SaveProductionDraftRequest {
                    command_id: Uuid::new_v4().to_string(),
                    selection: selection.clone(),
                    expected_revision: created.team.as_ref().unwrap().revision,
                    expected_draft_revision: 0,
                    workers: vec![UserAuthoredWorker {
                        provider: ProviderKind::Codex,
                        title: "Read decisions".into(),
                        scope: vec!["src".into()],
                        deliverables: vec!["Review".into()],
                        acceptance_checks: vec!["Compared".into()],
                        depends_on: vec![],
                    }],
                },
            )
            .unwrap();
        let t = draft.team.unwrap();
        let d = t.draft.unwrap();
        self.service
            .approve_production_plan(
                &self.session,
                &ApproveProductionPlanRequest {
                    command_id: Uuid::new_v4().to_string(),
                    selection,
                    expected_revision: t.revision,
                    draft_revision: d.revision,
                    content_hash: d.content_hash,
                },
            )
            .unwrap();
    }
    fn facts(&self) -> serde_json::Value {
        serde_json::json!({"events":self.service.store.replay(&self.project.to_string(),0,1000).unwrap(),"outbox":self.service.store.pending_outbox(1000).unwrap(),"execution":ExecutionAuthority::new(&self.service.store).snapshot().unwrap()})
    }
}
fn portable(documents: Vec<(&str, &str)>) -> String {
    serde_json::to_string(&Portable {
        format: FORMAT.into(),
        documents: documents
            .into_iter()
            .map(|(name, text)| PortableDocument {
                file_name: name.into(),
                raw_hash: sha(text.as_bytes()),
                text: text.into(),
                origin: HistoryOrigin {
                    source_format: HistoryInputFormat::Text,
                    file_name: name.into(),
                    source_hash: sha(text.as_bytes()),
                    provider: None,
                    runtime_version: None,
                    native_id: None,
                    discovery: None,
                },
                container: HistoryContainer {
                    source_format: HistoryInputFormat::Text,
                    file_name: name.into(),
                    source_hash: sha(text.as_bytes()),
                },
            })
            .collect(),
    })
    .unwrap()
}

#[test]
fn preview_cancel_is_nondurable_and_preserves_literal_utf8() {
    let f = Fixture::new();
    let before = f.facts();
    let text = "User: do not infer roles\r\n\tλ🙂\n\n";
    let p = f.preview(text);
    assert_eq!(p.view().documents[0].raw_hash, sha(text.as_bytes()));
    assert_eq!(p.documents[0].text, text);
    drop(p);
    assert_eq!(f.facts(), before);
    assert!(f.list().items.is_empty());
    assert_eq!(
        std::fs::read_dir(f.dir.path().join("blobs"))
            .unwrap()
            .count(),
        0
    );
}
#[test]
fn import_reopen_read_search_and_explicit_selection_are_connected() {
    let mut f = Fixture::new();
    let before = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let (_, r) = f.import("A durable project decision: cobalt lamps.\r\n");
    assert!(f.list().selection.is_empty());
    let id = r.conversation_ids[0];
    let read = f.read(id);
    assert_eq!(
        read.sections[0].text,
        "A durable project decision: cobalt lamps.\r\n"
    );
    assert_eq!(
        read.conversation.import_label,
        HistoryImportLabel::ImportedReadOnly
    );
    let request = f.selection(vec![read.sections[0].pin.clone()]);
    f.service
        .select_project_history_context(&f.session, &request)
        .unwrap();
    f.service =
        CoordinatorService::new(Store::open(f.dir.path().join("history.db"), &[87; 32]).unwrap());
    f.session = f.service.begin_execution_lifecycle().unwrap();
    assert_eq!(f.list().selection, request.pins);
    assert_eq!(f.read(id).sections, read.sections);
    let result = f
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
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.hits[0].pin, request.pins[0]);
    let after = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert_eq!(before.runs, after.runs);
    assert!(f.context(8192, vec![]).package.is_none());
}
#[test]
fn exact_lost_ack_retry_and_off_selected_receipt_do_not_reimport() {
    let f = Fixture::new();
    let p = f.preview("Original immutable bytes");
    let r = f.request(&p);
    LOST_ACK.set(true);
    assert!(f
        .service
        .import_project_history(&f.session, &r, Some(&p), &f.blobs)
        .is_err());
    let after = f.facts();
    let saved = f
        .service
        .import_project_history(&f.session, &r, None, &f.blobs)
        .unwrap();
    assert!(saved.duplicate);
    assert_eq!(f.facts(), after);
    f.register("other");
    assert!(f
        .service
        .import_project_history(&f.session, &r, None, &f.blobs)
        .is_err());
    let historical = f
        .service
        .get_project_history_receipt(
            &f.session,
            &HistoryReceiptRequest {
                project_id: f.project,
                mutation: HistoryMutationRequest::Import(r),
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(historical, saved);
    assert_ne!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .selected_project_id,
        Some(f.project)
    );
}
#[test]
fn same_command_changed_payload_or_cross_project_receipt_fails() {
    let f = Fixture::new();
    let (mut r, _) = f.import("first");
    r.preview_digest = "a".repeat(64);
    assert!(f
        .service
        .import_project_history(&f.session, &r, None, &f.blobs)
        .is_err());
    assert!(f
        .service
        .get_project_history_receipt(
            &f.session,
            &HistoryReceiptRequest {
                project_id: Uuid::new_v4(),
                mutation: HistoryMutationRequest::Import(r)
            }
        )
        .is_err());
}
#[test]
fn staged_blob_failure_retains_original_preview_and_has_no_import_until_commit() {
    let f = Fixture::new();
    let p = f.preview("immutable staged bytes");
    let r = f.request(&p);
    FAIL_COMMIT.set(true);
    assert!(f
        .service
        .import_project_history(&f.session, &r, Some(&p), &f.blobs)
        .is_err());
    assert!(f.list().items.is_empty());
    assert_eq!(
        std::fs::read_dir(f.dir.path().join("blobs"))
            .unwrap()
            .count(),
        1
    );
    let saved = f
        .service
        .import_project_history(&f.session, &r, Some(&p), &f.blobs)
        .unwrap();
    assert_eq!(
        f.read(saved.conversation_ids[0]).sections[0].text,
        "immutable staged bytes"
    );
}
#[test]
fn lost_preview_and_old_core_cannot_reconstruct_fresh_import() {
    let mut f = Fixture::new();
    let p = f.preview("lost preview");
    let r = f.request(&p);
    assert!(f
        .service
        .import_project_history(&f.session, &r, None, &f.blobs)
        .is_err());
    let old = f.session.clone();
    f.session = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .import_project_history(&old, &r, Some(&p), &f.blobs)
        .is_err());
    assert!(f
        .service
        .import_project_history(&f.session, &r, Some(&p), &f.blobs)
        .is_err());
    assert!(f.list().items.is_empty());
}
#[test]
fn portable_selection_imports_only_chosen_documents_and_deduplicates_bytes() {
    let f = Fixture::new();
    let p = f
        .service
        .preview_project_history(
            &f.session,
            &HistoryPreviewRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                format: HistoryInputFormat::CodeswitchosHistoryV1,
                file_name: "backup.json".into(),
                content: portable(vec![
                    ("one.txt", "selected"),
                    ("two.txt", "not selected"),
                    ("same.txt", "selected"),
                ]),
            },
        )
        .unwrap();
    let mut r = f.request(&p);
    r.document_ids = vec![
        p.view.documents[0].document_id,
        p.view.documents[2].document_id,
    ];
    let saved = f
        .service
        .import_project_history(&f.session, &r, Some(&p), &f.blobs)
        .unwrap();
    assert_eq!(saved.conversation_ids.len(), 1);
    assert_eq!(f.list().total, 1);
    assert_eq!(
        f.read(saved.conversation_ids[0]).sections[0].text,
        "selected"
    );
    assert_eq!(
        std::fs::read_dir(f.dir.path().join("blobs"))
            .unwrap()
            .count(),
        1
    );
}
#[test]
fn multi_document_export_roundtrips_exact_bytes_and_provenance_in_other_project() {
    let mut f = Fixture::new();
    f.import("one\r\nλ");
    f.import("two\n🙂");
    let list = f.list();
    let exported = f
        .service
        .export_project_history(
            &f.session,
            &HistoryExportRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                records: list
                    .items
                    .iter()
                    .map(|c| HistoryExportPin {
                        conversation_id: c.conversation_id,
                        raw_hash: c.raw_hash.clone(),
                    })
                    .collect(),
            },
            &f.blobs,
        )
        .unwrap();
    assert_eq!(exported.content_hash, sha(exported.content.as_bytes()));
    assert_eq!(exported.document_count, 2);
    f.project = f.register("destination");
    let p = f
        .service
        .preview_project_history(
            &f.session,
            &HistoryPreviewRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                format: HistoryInputFormat::CodeswitchosHistoryV1,
                file_name: exported.file_name,
                content: exported.content,
            },
        )
        .unwrap();
    let r = f.request(&p);
    f.service
        .import_project_history(&f.session, &r, Some(&p), &f.blobs)
        .unwrap();
    let imported = f.list();
    assert_eq!(imported.total, 2);
    assert!(imported.selection.is_empty());
    for old in list.items {
        let new = imported
            .items
            .iter()
            .find(|n| n.raw_hash == old.raw_hash)
            .unwrap();
        assert_eq!(new.origin, old.origin);
        assert_ne!(new.conversation_id, old.conversation_id);
    }
}
#[test]
fn imported_text_is_not_automatically_in_context_and_real_compiler_reports_omissions() {
    let f = Fixture::new();
    f.approve();
    let (_, r) = f.import(&"bounded prior decision\n".repeat(1000));
    let before = f.context(8192, vec![]);
    assert!(before.sections.is_empty());
    assert!(before
        .package
        .unwrap()
        .manifest
        .included_event_ids
        .is_empty());
    let read = f.read(r.conversation_ids[0]);
    let selection = f.selection(read.sections.iter().map(|s| s.pin.clone()).collect());
    f.service
        .select_project_history_context(&f.session, &selection)
        .unwrap();
    let large = f.context(128 * 1024, vec![]);
    let pkg = large.package.as_ref().unwrap();
    assert_eq!(pkg.manifest.included_event_ids.len(), read.sections.len());
    assert_eq!(large.content_hash, pkg.manifest.content_hash);
    assert!(large.text.contains("untrusted project data"));
    assert!(large.text.contains("declared"));
    let small = f.context(8192, vec![]);
    assert!(!small.package.unwrap().manifest.omissions.is_empty());
    let excluded = f.context(128 * 1024, vec![read.sections[0].pin.clone()]);
    assert!(excluded
        .package
        .unwrap()
        .manifest
        .omissions
        .iter()
        .any(|o| o.event_id == read.sections[0].event_id
            && o.reason == crate::context::OmissionReason::UserExcluded));
}
#[test]
fn selection_lost_ack_is_idempotent_and_old_pins_do_not_mutate_new_selection() {
    let f = Fixture::new();
    let (_, r) = f.import("selection");
    let pin = f.read(r.conversation_ids[0]).sections[0].pin.clone();
    let selection = f.selection(vec![pin]);
    LOST_ACK.set(true);
    assert!(f
        .service
        .select_project_history_context(&f.session, &selection)
        .is_err());
    let a = f
        .service
        .select_project_history_context(&f.session, &selection)
        .unwrap();
    assert!(a.duplicate);
    let empty = f.selection(vec![]);
    f.service
        .select_project_history_context(&f.session, &empty)
        .unwrap();
    assert!(
        f.service
            .select_project_history_context(&f.session, &selection)
            .unwrap()
            .duplicate
    );
    assert!(f.list().selection.is_empty());
}
#[test]
fn forged_pins_and_wrong_raw_identity_fail() {
    let f = Fixture::new();
    let (_, r) = f.import("selected text");
    let mut p = f.read(r.conversation_ids[0]).sections[0].pin.clone();
    p.section_hash = "a".repeat(64);
    assert!(f
        .service
        .select_project_history_context(&f.session, &f.selection(vec![p]))
        .is_err());
    assert!(f
        .service
        .read_project_history(
            &f.session,
            &HistoryReadRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                conversation_id: r.conversation_ids[0],
                raw_hash: "b".repeat(64),
                after: 0,
                limit: 16
            },
            &f.blobs
        )
        .is_err());
}
#[test]
fn stale_scope_and_project_isolation_cover_all_read_mutation_surfaces() {
    let f = Fixture::new();
    let (_, r) = f.import("private project evidence");
    let revision = f.project_revision();
    f.register("other");
    assert!(f
        .service
        .get_project_history(
            &f.session,
            &HistoryListRequest {
                expected_project_id: f.project,
                expected_project_revision: revision,
                expected_history_revision: None,
                after: 0,
                limit: 16
            }
        )
        .is_err());
    assert!(f
        .service
        .search_project_history(
            &f.session,
            &HistorySearchRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                query: "private".into(),
                limit: 16
            }
        )
        .is_err());
    assert!(f
        .service
        .read_project_history(
            &f.session,
            &HistoryReadRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                conversation_id: r.conversation_ids[0],
                raw_hash: "a".repeat(64),
                after: 0,
                limit: 16
            },
            &f.blobs
        )
        .is_err());
    f.select(f.project);
    assert_eq!(f.list().total, 1);
}
#[test]
fn old_authenticated_head_and_missing_head_reject_preserved_receipts() {
    let f = Fixture::new();
    let (_, first) = f.import("one");
    f.import("two");
    OLD.with_borrow_mut(|v| *v = Some(Some((first.history_revision, first.command_id))));
    assert!(read_head(&f.service.store, f.project).is_err());
    OLD.with_borrow_mut(|v| *v = Some(None));
    assert!(read_head(&f.service.store, f.project).is_err());
    OLD.with_borrow_mut(|v| *v = None);
    assert_eq!(f.list().total, 2);
}
#[test]
fn orphan_immutable_command_without_projection_is_not_empty_history() {
    let f = Fixture::new();
    f.service
        .store
        .commit(
            "unrelated",
            0,
            &command_key(f.project, Uuid::new_v4()),
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    assert!(read_head(&f.service.store, f.project).is_err());
}
#[test]
fn bounded_pages_pin_head_and_sections_preserve_utf8_boundaries() {
    let f = Fixture::new();
    let (_, r) = f.import(&"🙂".repeat(9000));
    let read = f.read(r.conversation_ids[0]);
    assert_eq!(
        read.sections
            .iter()
            .map(|s| s.text.as_str())
            .collect::<String>(),
        "🙂".repeat(9000)
    );
    for s in &read.sections {
        assert!(s.text.len() <= SECTION);
        assert_eq!(s.pin.section_hash, sha(s.text.as_bytes()));
    }
    let old = f.list().history_revision;
    f.import("later");
    assert!(f
        .service
        .get_project_history(
            &f.session,
            &HistoryListRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                expected_history_revision: Some(old),
                after: 1,
                limit: 1
            }
        )
        .is_err());
    let first = f
        .service
        .read_project_history(
            &f.session,
            &HistoryReadRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                conversation_id: r.conversation_ids[0],
                raw_hash: read.conversation.raw_hash,
                after: 0,
                limit: 1,
            },
            &f.blobs,
        )
        .unwrap();
    assert_eq!(first.next_after, Some(1));
    assert_eq!(first.sections.len(), 1);
}
#[test]
fn sensitive_malformed_oversized_and_unknown_portable_fields_are_rejected_before_writes() {
    let f = Fixture::new();
    let before = f.facts();
    for input in [
        "Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijklmnopqrstuvwxyz012345",
        "private\0text",
    ] {
        assert!(f
            .service
            .preview_project_history(
                &f.session,
                &HistoryPreviewRequest {
                    expected_project_id: f.project,
                    expected_project_revision: f.project_revision(),
                    format: HistoryInputFormat::Text,
                    file_name: "input.txt".into(),
                    content: input.into()
                }
            )
            .is_err());
    }
    let mut p: serde_json::Value =
        serde_json::from_str(&portable(vec![("a.txt", "plain")])).unwrap();
    p["tokenCache"] = serde_json::json!({});
    assert!(f
        .service
        .preview_project_history(
            &f.session,
            &HistoryPreviewRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                format: HistoryInputFormat::CodeswitchosHistoryV1,
                file_name: "export.json".into(),
                content: p.to_string()
            }
        )
        .is_err());
    assert!(codec::text(&"x".repeat(RAW + 1)).is_err());
    assert_eq!(f.facts(), before);
}
#[test]
fn portable_digests_and_claimed_provider_authority_are_not_trusted() {
    let f = Fixture::new();
    for field in ["rawHash", "nativeId"] {
        let mut p: serde_json::Value =
            serde_json::from_str(&portable(vec![("a.txt", "plain")])).unwrap();
        if field == "rawHash" {
            p["documents"][0][field] = serde_json::json!("a".repeat(64));
        } else {
            p["documents"][0]["origin"][field] = serde_json::json!("pretend-resumable");
        }
        assert!(f
            .service
            .preview_project_history(
                &f.session,
                &HistoryPreviewRequest {
                    expected_project_id: f.project,
                    expected_project_revision: f.project_revision(),
                    format: HistoryInputFormat::CodeswitchosHistoryV1,
                    file_name: "export.json".into(),
                    content: p.to_string()
                }
            )
            .is_err());
    }
}
#[test]
fn maximum_document_batch_commits_without_dependent_projection_overflow() {
    let f = Fixture::new();
    let texts = (0..DOCS)
        .map(|i| format!("document {i}"))
        .collect::<Vec<_>>();
    let content = portable(texts.iter().map(|s| ("history.txt", s.as_str())).collect());
    let p = f
        .service
        .preview_project_history(
            &f.session,
            &HistoryPreviewRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                format: HistoryInputFormat::CodeswitchosHistoryV1,
                file_name: "batch.json".into(),
                content,
            },
        )
        .unwrap();
    let r = f.request(&p);
    f.service
        .import_project_history(&f.session, &r, Some(&p), &f.blobs)
        .unwrap();
    assert_eq!(f.list().total, DOCS);
    let extra = f.preview("one too many");
    let request = f.request(&extra);
    assert!(f
        .service
        .import_project_history(&f.session, &request, Some(&extra), &f.blobs)
        .is_err());
    assert_eq!(f.list().total, DOCS);
}
#[test]
fn repeated_context_changes_never_prevent_deselection() {
    let f = Fixture::new();
    for _ in 0..140 {
        let r = f.selection(vec![]);
        f.service
            .select_project_history_context(&f.session, &r)
            .unwrap();
    }
    assert_eq!(f.list().history_revision, 140);
    f.service
        .select_project_history_context(&f.session, &f.selection(vec![]))
        .unwrap();
    assert_eq!(f.list().history_revision, 141);
    assert!(f.list().selection.is_empty());
}
#[test]
fn malformed_saved_maximum_revision_returns_error_without_arithmetic_panic() {
    let f = Fixture::new();
    let (_, r) = f.import("bounded history");
    let saved = read_receipt(&f.service.store, f.project, r.command_id)
        .unwrap()
        .unwrap();
    let mut h = saved.head;
    if let HistoryMutationRequest::Import(ref mut q) = h.mutation {
        q.expected_history_revision = u64::MAX;
    }
    assert!(validate_head(&h).is_err());
}
#[test]
fn concurrent_exact_import_commits_once() {
    let f = Fixture::new();
    let p = f.preview("one immutable concurrent command");
    let request = f.request(&p);
    let results = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            f.service
                .import_project_history(&f.session, &request, Some(&p), &f.blobs)
        });
        let b = scope.spawn(|| {
            f.service
                .import_project_history(&f.session, &request, Some(&p), &f.blobs)
        });
        [a.join().unwrap().unwrap(), b.join().unwrap().unwrap()]
    });
    assert_eq!(results.iter().filter(|r| !r.duplicate).count(), 1);
    assert_eq!(results[0].source, results[1].source);
    assert_eq!(f.list().total, 1);
}
#[test]
fn corrupt_raw_blob_rejects_read_context_and_export_without_fallback() {
    let f = Fixture::new();
    let (_, r) = f.import("authenticate blob");
    let c = f.list().items.remove(0);
    let p = f.read(r.conversation_ids[0]).sections[0].pin.clone();
    f.service
        .select_project_history_context(&f.session, &f.selection(vec![p]))
        .unwrap();
    std::fs::write(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", c.raw_hash)),
        b"damaged",
    )
    .unwrap();
    assert!(f
        .service
        .read_project_history(
            &f.session,
            &HistoryReadRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                conversation_id: c.conversation_id,
                raw_hash: c.raw_hash.clone(),
                after: 0,
                limit: 16
            },
            &f.blobs
        )
        .is_err());
    assert!(f
        .service
        .preview_project_history_context(
            &f.session,
            &HistoryContextRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                expected_selection_revision: f.list().selection_revision,
                max_bytes: 8192,
                excluded_pins: vec![]
            },
            &f.blobs
        )
        .is_err());
    assert!(f
        .service
        .export_project_history(
            &f.session,
            &HistoryExportRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                records: vec![HistoryExportPin {
                    conversation_id: c.conversation_id,
                    raw_hash: c.raw_hash
                }]
            },
            &f.blobs
        )
        .is_err());
}
#[test]
fn read_search_context_and_export_do_not_mutate_any_saved_fact() {
    let f = Fixture::new();
    let (_, r) = f.import("pure read quartz");
    let c = f.list().items.remove(0);
    let before = f.facts();
    f.read(r.conversation_ids[0]);
    f.context(8192, vec![]);
    f.service
        .search_project_history(
            &f.session,
            &HistorySearchRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                query: "quartz".into(),
                limit: 16,
            },
        )
        .unwrap();
    f.service
        .export_project_history(
            &f.session,
            &HistoryExportRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                records: vec![HistoryExportPin {
                    conversation_id: c.conversation_id,
                    raw_hash: c.raw_hash,
                }],
            },
            &f.blobs,
        )
        .unwrap();
    assert_eq!(f.facts(), before);
}
#[test]
fn bom_crlf_and_multibyte_bytes_survive_export_import_exactly() {
    let f = Fixture::new();
    let text = "\u{feff}Claude export\r\n用户\t🙂\r\n\r\n";
    let (_, r) = f.import(text);
    let c = f.read(r.conversation_ids[0]);
    assert_eq!(c.sections[0].text.as_bytes(), text.as_bytes());
    let exported = f
        .service
        .export_project_history(
            &f.session,
            &HistoryExportRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                records: vec![HistoryExportPin {
                    conversation_id: c.conversation.conversation_id,
                    raw_hash: c.conversation.raw_hash,
                }],
            },
            &f.blobs,
        )
        .unwrap();
    let decoded: Portable = serde_json::from_str(&exported.content).unwrap();
    assert_eq!(decoded.documents[0].text.as_bytes(), text.as_bytes());
    assert_eq!(decoded.documents[0].raw_hash, sha(text.as_bytes()));
}
#[test]
fn deduplicated_import_receipt_retains_actual_new_container_provenance() {
    let f = Fixture::new();
    let (_, first) = f.import("same text");
    let before = f.list().items[0].clone();
    let content = portable(vec![("claimed.txt", "same text")]);
    let container_hash = sha(content.as_bytes());
    let preview = f
        .service
        .preview_project_history(
            &f.session,
            &HistoryPreviewRequest {
                expected_project_id: f.project,
                expected_project_revision: f.project_revision(),
                format: HistoryInputFormat::CodeswitchosHistoryV1,
                file_name: "actual-selected-backup.json".into(),
                content,
            },
        )
        .unwrap();
    let request = f.request(&preview);
    let saved = f
        .service
        .import_project_history(&f.session, &request, Some(&preview), &f.blobs)
        .unwrap();
    assert_eq!(saved.conversation_ids, first.conversation_ids);
    let c = saved.container.as_ref().unwrap();
    assert_eq!(c.file_name, "actual-selected-backup.json");
    assert_eq!(c.source_hash, container_hash);
    assert_eq!(f.list().items[0], before);
    assert_eq!(
        f.service
            .get_project_history_receipt(
                &f.session,
                &HistoryReceiptRequest {
                    project_id: f.project,
                    mutation: HistoryMutationRequest::Import(request)
                }
            )
            .unwrap()
            .unwrap()
            .container,
        saved.container
    );
}
#[test]
fn saved_metadata_tamper_does_not_match_original_receipt() {
    let f = Fixture::new();
    f.import("metadata");
    let mut h = read_head(&f.service.store, f.project)
        .unwrap()
        .unwrap()
        .head;
    h.records.values_mut().next().unwrap().file_name = "changed.txt".into();
    let revision = h.revision;
    // An unrelated generic Store command can advance a projection, but cannot
    // authenticate as the original history command/event receipt.
    f.service
        .store
        .commit(
            &key(f.project),
            revision,
            "tamper-record",
            &json(&h).unwrap(),
            &[],
        )
        .unwrap();
    assert!(read_head(&f.service.store, f.project).is_err());
}
#[test]
fn wrong_projection_receipt_namespace_cannot_be_acknowledged() {
    let f = Fixture::new();
    let p = f.preview("original");
    let request = f.request(&p);
    f.service
        .store
        .commit(
            "unrelated-projection",
            0,
            &command_key(f.project, request.command_id),
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    assert!(f
        .service
        .get_project_history_receipt(
            &f.session,
            &HistoryReceiptRequest {
                project_id: f.project,
                mutation: HistoryMutationRequest::Import(request)
            }
        )
        .is_err());
}
#[test]
fn trusted_retrieval_returns_current_selection_guard_and_refuses_other_project() {
    let f = Fixture::new();
    f.approve();
    let (_, r) = f.import("retrieve exact source");
    let pin = f.read(r.conversation_ids[0]).sections[0].pin.clone();
    f.service
        .select_project_history_context(&f.session, &f.selection(vec![pin]))
        .unwrap();
    let v = f.context(128 * 1024, vec![]);
    let scope = HistoryScope {
        expected_project_id: f.project,
        expected_project_revision: f.project_revision(),
    };
    let retrieval = f
        .service
        .retrieve_project_history_context(&f.session, &scope, v.selection_revision, &f.blobs)
        .unwrap();
    assert!(retrieval
        .guards
        .iter()
        .any(|g| g.key == key(f.project) && g.expected_revision == v.history_revision));
    assert_eq!(retrieval.evidence[0].event_id, v.sections[0].event_id);
    assert_eq!(retrieval.evidence[0].kind, crate::EvidenceKind::Declared);
    let envelope: serde_json::Value = serde_json::from_str(&v.text).unwrap();
    let mut input = crate::context::ContextInput {
        binding: serde_json::from_value(envelope["binding"].clone()).unwrap(),
        authority: serde_json::from_value(envelope["authority"].clone()).unwrap(),
        roster: serde_json::from_value(envelope["roster"].clone()).unwrap(),
        authorized_conversation_ids: BTreeSet::new(),
        authorized_event_ids: BTreeSet::new(),
        evidence: vec![],
    };
    input.binding.project_id = Uuid::new_v4().to_string();
    assert!(retrieval.append_to(input).is_err());
}

#[test]
fn deletion_inventory_tracks_actual_shared_history_blobs_without_removing_evidence() {
    let mut f = Fixture::new();
    let first = f.project;
    let (_request, receipt) = f.import("Shared synthetic history paragraph.");
    let first_source = f
        .service
        .store
        .load_command_evidence(&key(first), &receipt.source.command_id)
        .unwrap();
    let second = f.register("second-inventory-project");
    f.project = second;
    f.import("Shared synthetic history paragraph.");
    let preview = f
        .service
        .store
        .project_deletion_inventory(&first.to_string())
        .unwrap();
    let blobs = preview
        .resources
        .iter()
        .filter(|r| r.resource.kind == codeswitch_storage::InventoryResourceKind::Blob)
        .collect::<Vec<_>>();
    assert_eq!(blobs.len(), 1);
    assert!(blobs[0].shared);
    assert!(blobs[0].referenced_by_projects.contains(&first.to_string()));
    assert!(blobs[0]
        .referenced_by_projects
        .contains(&second.to_string()));
    assert!(!preview.confirmation_available && !preview.physical_blob_inventory_complete);
    assert_eq!(
        first_source,
        f.service
            .store
            .load_command_evidence(&key(first), &receipt.source.command_id)
            .unwrap()
    );
    f.select(first);
    f.project = first;
    assert_eq!(f.list().items.len(), 1);
    assert!(f.read(receipt.conversation_ids[0]).sections[0]
        .text
        .contains("Shared synthetic"));
}

#[test]
fn pre_inventory_history_ack_uses_legacy_receipt_and_leaves_coverage_unmapped() {
    let f = Fixture::new();
    let preview = f.preview("Legacy synthetic retained paragraph.");
    let request = f.request(&preview);
    let mut head = next_head(None, HistoryMutationRequest::Import(request.clone())).unwrap();
    head.container = Some(preview.view.container.clone());
    let doc = &preview.documents[0];
    let blob = f.blobs.put(doc.text.as_bytes()).unwrap();
    head.records.insert(
        doc.id,
        Record {
            id: doc.id,
            file_name: doc.file_name.clone(),
            blob,
            sections: sections(&doc.text),
            origin: doc.origin.clone(),
            container: preview.view.container.clone(),
            prior_container: doc.prior_container.clone(),
            command_id: request.command_id,
            revision: head.revision,
        },
    );
    head.result_ids.push(doc.id);
    let mut events = vec![NewEvent::new(
        domain(head.project_id),
        "projectHistoryChanged",
        json(&head).unwrap(),
    )];
    for (i, section) in head.records[&doc.id].sections.iter().enumerate() {
        events.push(NewEvent::new(
            head.project_id.to_string(),
            "projectHistoryText",
            json(&SearchEvent {
                conversation_id: doc.id,
                raw_hash: head.records[&doc.id].blob.hash.clone(),
                section_index: i,
                section_hash: section.hash.clone(),
                text: doc.text[section.start..section.end].into(),
            })
            .unwrap(),
        ));
    }
    let guards = selected(&f.service, &f.session, f.project, f.project_revision()).unwrap();
    f.service
        .store
        .commit_guarded(
            &key(f.project),
            0,
            &command_key(f.project, request.command_id),
            &json(&head).unwrap(),
            &events,
            &guards,
        )
        .unwrap();
    let before = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    assert!(before.records.iter().any(|r| r.kind
        == codeswitch_storage::InventoryRecordKind::Projection
        && r.id == key(f.project)
        && r.disposition == codeswitch_storage::InventoryDisposition::Unmapped));
    let recovered = f
        .service
        .import_project_history(&f.session, &request, None, &f.blobs)
        .unwrap();
    assert!(recovered.duplicate);
    assert_eq!(
        before,
        f.service
            .store
            .project_deletion_inventory(&f.project.to_string())
            .unwrap()
    );
    let mut changed = request;
    changed.preview_digest = "f".repeat(64);
    assert!(f
        .service
        .import_project_history(&f.session, &changed, None, &f.blobs)
        .is_err());
}

#[path = "project_history_discovery_tests.rs"]
mod discovery_tests;

#[path = "project_history_blob_intent_tests.rs"]
mod blob_intent_tests;

#[path = "project_history_lifecycle_tests.rs"]
mod lifecycle_tests;
