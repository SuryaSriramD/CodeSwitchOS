use super::*;
use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::cell::{Cell, RefCell};
#[path = "skills_access_tests.rs"]
pub(super) mod access;
#[path = "skills_blob_intent_tests.rs"]
mod blob_intent;
#[path = "skills_inventory_tests.rs"]
mod inventory;
thread_local! {
    static LOST:Cell<bool>=const{Cell::new(false)};
    static FAIL:Cell<bool>=const{Cell::new(false)};
    static AFTER_SWITCH:Cell<Option<Uuid>>=const{Cell::new(None)};
    static MISSING_RECEIPT:Cell<Option<Uuid>>=const{Cell::new(None)};
    static OLD:RefCell<Option<Option<codeswitch_storage::Projection>>>=const{RefCell::new(None)};
}
pub(super) fn receipt_unavailable(id: Uuid) -> bool {
    MISSING_RECEIPT.get() == Some(id)
}
pub(super) fn before_commit() -> Result<()> {
    if FAIL.replace(false) {
        Err(Error::Persistence("synthetic unavailable commit".into()))
    } else {
        Ok(())
    }
}
pub(super) fn after_commit() -> Result<()> {
    if LOST.replace(false) {
        Err(Error::Persistence("synthetic lost ACK".into()))
    } else {
        Ok(())
    }
}
pub(super) fn after_byte_work(service: &CoordinatorService, session: &CoreSession) -> Result<()> {
    if let Some(project_id) = AFTER_SWITCH.take() {
        let c = service.project_catalog(session)?;
        service.open_project_fixture(
            session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: c.selected_project_id,
                expected_project_revision: c.project_revision,
                expected_catalog_revision: c.revision,
                operation: ProjectOpenOperation::Select { project_id },
            },
        )?;
    }
    Ok(())
}
pub(super) fn projection_read(
    _: &Store,
    _: Uuid,
    current: Option<codeswitch_storage::Projection>,
) -> Result<Option<codeswitch_storage::Projection>> {
    Ok(OLD.with_borrow(|p| p.clone()).unwrap_or(current))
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
            CoordinatorService::new(Store::open(dir.path().join("skills.db"), &[86; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[86; 32]).unwrap();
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
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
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
                        root_path: path.to_str().unwrap().into(),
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
    fn scope(&self) -> SkillScope {
        SkillScope {
            expected_project_id: self.project,
            expected_project_revision: self
                .service
                .project_catalog(&self.session)
                .unwrap()
                .project_revision,
        }
    }
    fn rev(&self) -> u64 {
        self.service
            .skills()
            .list(&self.session, &self.scope(), None, 0, 16)
            .unwrap()
            .registry_revision
    }
    fn preview(&self, b: &PortableSkillBundle) -> PreparedSkillImport {
        self.service
            .skills()
            .preview_import(
                &self.session,
                &self.scope(),
                &serde_json::to_vec(b).unwrap(),
            )
            .unwrap()
    }
    fn request(&self, p: &PreparedSkillImport) -> SkillImportRequest {
        let v = p.view();
        SkillImportRequest {
            command_id: Uuid::new_v4(),
            scope: self.scope(),
            expected_registry_revision: self.rev(),
            preview_id: v.preview_id,
            input_hash: v.input_hash,
            reference: v.reference,
        }
    }
    fn import(&self, b: &PortableSkillBundle) -> (SkillVersionRef, SkillReceipt) {
        let p = self.preview(b);
        let r = self.request(&p);
        let receipt = self
            .service
            .skills()
            .commit_import(&self.session, &r, Some(&p), &self.blobs)
            .unwrap();
        (r.reference, receipt)
    }
    fn inspect(&self, r: &SkillVersionRef) -> SkillInspection {
        self.service
            .skills()
            .inspect(&self.session, &self.scope(), r, &target())
            .unwrap()
    }
    fn scope_request(&self, r: &SkillVersionRef) -> SkillScopeRequest {
        let report = self.inspect(r);
        SkillScopeRequest {
            command_id: Uuid::new_v4(),
            scope: self.scope(),
            expected_registry_revision: self.rev(),
            reference: r.clone(),
            target: target(),
            inspection_digest: report.inspection_digest,
            desired_enabled: true,
        }
    }
}
fn target() -> SkillTarget {
    SkillTarget {
        provider: SkillProvider::Codex,
        role: SkillRole::Worker,
    }
}
fn file(path: &str, class: SkillFileClass, mode: u32, raw: &[u8]) -> SkillBundleFile {
    SkillBundleFile {
        path: path.into(),
        class,
        mode,
        data_base64: STANDARD.encode(raw),
    }
}
fn package(name: &str) -> PortableSkillBundle {
    PortableSkillBundle {
        format: bundle::FORMAT.into(),
        sidecar: SkillSidecar {
            namespace: "local".into(),
            name: name.into(),
            version: "1.0".into(),
            origin: "explicit local import".into(),
            license: "MIT".into(),
            entrypoints: vec!["SKILL.md".into()],
            dependencies: vec![],
            declared_permissions: vec![],
            native_only: None,
            overlay_base: None,
        },
        files: vec![file(
            "SKILL.md",
            SkillFileClass::Instruction,
            0o644,
            b"# Skill\nReview the project.\n",
        )],
    }
}
fn decoded(b: &PortableSkillBundle) -> bundle::DecodedBundle {
    bundle::decode(&serde_json::to_vec(b).unwrap()).unwrap()
}
#[test]
fn complete_bundle_preserves_binary_modes_provider_metadata_and_unicode() {
    let f = Fixture::new();
    let mut b = package("complete");
    b.files.extend([
        file(
            "scripts/check.py",
            SkillFileClass::Script,
            0o755,
            b"print('inert')\n",
        ),
        file(
            "references/café.md",
            SkillFileClass::Reference,
            0o640,
            "雪\r\n".as_bytes(),
        ),
        file(
            "assets/雪.bin",
            SkillFileClass::Asset,
            0o600,
            &[0, 255, 128, 1],
        ),
        file(
            "provider/settings.toml",
            SkillFileClass::ProviderMetadata,
            0o644,
            b"unknown_custom = 7\n",
        ),
        file("other/opaque", SkillFileClass::Other, 0o444, b"retained"),
    ]);
    let (r, _) = f.import(&b);
    let out = f
        .service
        .skills()
        .export(&f.session, &f.scope(), &r, &f.blobs)
        .unwrap();
    let restored: PortableSkillBundle = serde_json::from_str(&out.content).unwrap();
    b.files.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(restored, b);
    assert_eq!(sha(out.content.as_bytes()), out.content_hash);
    assert!(!out.execution_available);
    let report = f.inspect(&r);
    for reason in [
        "pathPortabilityUnverified",
        "providerMetadataUninterpreted",
        "scriptPrerequisitesUnverified",
        "nativeInvocationUnverified",
    ] {
        assert!(report.blockers.iter().any(|r| r == reason));
    }
    assert!(!report.effective_enabled);
}
#[test]
fn unicode_normalization_forms_remain_distinct_exact_inert_bytes() {
    let mut b = package("unicode");
    b.files.extend([
        file("café", SkillFileClass::Asset, 0o600, b"composed"),
        file("cafe\u{301}", SkillFileClass::Asset, 0o600, b"decomposed"),
        file("雪/文", SkillFileClass::Reference, 0o644, b"unicode"),
    ]);
    let d = decoded(&b);
    let again = bundle::decode(&d.canonical).unwrap();
    assert_eq!(again.reference, d.reference);
    assert!(again.files.iter().any(|f| f.path == "café"));
    assert!(again.files.iter().any(|f| f.path == "cafe\u{301}"));
    assert_ne!(
        again
            .files
            .iter()
            .find(|f| f.path == "café")
            .unwrap()
            .sha256,
        again
            .files
            .iter()
            .find(|f| f.path == "cafe\u{301}")
            .unwrap()
            .sha256
    );
}
#[test]
fn duplicate_keys_and_unknown_schema_reject_before_persistence() {
    let b = serde_json::to_string(&package("schema")).unwrap();
    let duplicate = b.replacen(
        "\"format\":",
        "\"format\":\"codeswitchos.skill.v1\",\"format\":",
        1,
    );
    assert!(bundle::decode(duplicate.as_bytes()).is_err());
    let duplicate = b.replacen("\"mode\":420", "\"mode\":420,\"mode\":420", 1);
    assert_ne!(duplicate, b);
    assert!(bundle::decode(duplicate.as_bytes()).is_err());
    let mut v = serde_json::to_value(package("unknown")).unwrap();
    v["approvals"] = serde_json::json!([]);
    assert!(bundle::decode(&serde_json::to_vec(&v).unwrap()).is_err());
}
#[test]
fn paths_reject_lexical_exact_ascii_aliases_and_file_parents() {
    for path in [
        "../outside",
        "a//b",
        "/absolute",
        "a/./b",
        "a\\b",
        "a\0b",
        "C:/absolute",
    ] {
        let mut b = package("bad");
        b.files.push(file(path, SkillFileClass::Asset, 0o600, b"x"));
        assert!(
            bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err(),
            "{path:?}"
        );
    }
    for paths in [
        ["x", "x"],
        ["File", "file"],
        ["café", "Café"],
        ["x", "x/child"],
    ] {
        let mut b = package("alias");
        for p in paths {
            b.files.push(file(p, SkillFileClass::Asset, 0o600, b"x"));
        }
        assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
    }
}
#[test]
fn bytes_modes_sidecar_and_opaque_metadata_all_change_identity() {
    let b = package("identity");
    let base = decoded(&b).reference;
    let mut variants = vec![];
    let mut v = b.clone();
    v.files[0].mode = 0o600;
    variants.push(v);
    let mut v = b.clone();
    v.files[0].data_base64 = STANDARD.encode(b"changed");
    variants.push(v);
    let mut v = b.clone();
    v.sidecar.license = "Apache-2.0".into();
    variants.push(v);
    let mut v = b.clone();
    v.files.push(file(
        "native.json",
        SkillFileClass::ProviderMetadata,
        0o644,
        b"{}",
    ));
    variants.push(v);
    for v in variants {
        assert_ne!(base, decoded(&v).reference);
    }
    let mut reordered = package("order");
    reordered
        .files
        .push(file("asset", SkillFileClass::Asset, 0o600, b"x"));
    let one = decoded(&reordered).reference;
    reordered.files.reverse();
    assert_eq!(one, decoded(&reordered).reference);
}
#[test]
fn raw_secret_patterns_are_screened_before_base64_storage() {
    let mut b = package("secret");
    b.files.push(file(
        "asset",
        SkillFileClass::Asset,
        0o600,
        b"-----BEGIN PRIVATE KEY-----\nnot-real\n-----END PRIVATE KEY-----",
    ));
    assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
    let mut b = package("secret-metadata");
    b.sidecar.origin = "-----BEGIN PRIVATE KEY-----synthetic-----END PRIVATE KEY-----".into();
    assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
}
#[test]
fn invalid_mode_base64_and_entrypoints_reject() {
    let mut b = package("bad");
    b.files[0].mode = 0o4644;
    assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
    let mut b = package("bad");
    b.files[0].data_base64 = "AB==".into();
    assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
    let mut b = package("bad");
    b.sidecar.entrypoints = vec!["missing".into()];
    assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
    let mut b = package("bad");
    b.files[0].data_base64 = STANDARD.encode([255]);
    assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
}
#[test]
fn bounds_reject_oversized_transport_files_paths_and_sidecar() {
    assert!(bundle::decode(&vec![b' '; bundle::PORTABLE_MAX + 1]).is_err());
    let mut b = package("count");
    for n in 0..bundle::FILES_MAX {
        b.files
            .push(file(&format!("x/{n}"), SkillFileClass::Asset, 0o600, b""));
    }
    assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
    let mut b = package("path");
    b.files[0].path = "x".repeat(513);
    assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
    let mut b = package("sidecar");
    b.sidecar.declared_permissions = vec!["x".repeat(512); 32];
    assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
    let mut b = package("raw");
    b.files.push(file(
        "huge",
        SkillFileClass::Asset,
        0o600,
        &vec![1; bundle::FILE_MAX + 1],
    ));
    assert!(bundle::decode(&serde_json::to_vec(&b).unwrap()).is_err());
}
#[test]
fn preview_is_nonmutating_and_missing_preview_cannot_import() {
    let f = Fixture::new();
    let p = f.preview(&package("preview"));
    let r = f.request(&p);
    assert_eq!(f.rev(), 0);
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &r, None, &f.blobs)
        .is_err());
    assert_eq!(f.rev(), 0);
    assert!(f
        .service
        .skills()
        .receipt(&f.session, f.project, r.command_id)
        .unwrap()
        .is_none());
}
#[test]
fn exact_lost_ack_recovers_original_without_preview_or_republishing() {
    let f = Fixture::new();
    let p = f.preview(&package("ack"));
    let r = f.request(&p);
    LOST.set(true);
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &r, Some(&p), &f.blobs)
        .is_err());
    assert_eq!(f.rev(), 1);
    let got = f
        .service
        .skills()
        .commit_import(&f.session, &r, None, &f.blobs)
        .unwrap();
    assert!(got.duplicate);
    assert_eq!(got.registry_revision, 1);
    let mut changed = r.clone();
    changed.input_hash = "a".repeat(64);
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &changed, None, &f.blobs)
        .is_err());
    assert_eq!(f.rev(), 1);
}
#[test]
fn failed_sql_can_retry_same_retained_preview_and_never_reconstruct() {
    let f = Fixture::new();
    let p = f.preview(&package("retry"));
    let r = f.request(&p);
    FAIL.set(true);
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &r, Some(&p), &f.blobs)
        .is_err());
    assert_eq!(f.rev(), 0);
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &r, None, &f.blobs)
        .is_err());
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &r, Some(&p), &f.blobs)
        .is_ok());
}
#[test]
fn original_project_receipt_survives_navigation_but_mutation_does_not() {
    let f = Fixture::new();
    let p = f.preview(&package("project"));
    let req = f.request(&p);
    let got = f
        .service
        .skills()
        .commit_import(&f.session, &req, Some(&p), &f.blobs)
        .unwrap();
    let other = f.register("two");
    f.select(other);
    assert_eq!(
        f.service
            .skills()
            .receipt(&f.session, f.project, req.command_id)
            .unwrap()
            .unwrap()
            .source,
        got.source
    );
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &req, Some(&p), &f.blobs)
        .is_err());
}
#[test]
fn original_preview_is_invalid_after_core_restart_saved_receipt_is_inert() {
    let f = Fixture::new();
    let p = f.preview(&package("restart"));
    let req = f.request(&p);
    f.service
        .skills()
        .commit_import(&f.session, &req, Some(&p), &f.blobs)
        .unwrap();
    let stale = f.preview(&package("stale"));
    let stale_req = f.request(&stale);
    let session = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .skills()
        .commit_import(&session, &stale_req, Some(&stale), &f.blobs)
        .is_err());
    let receipt = f
        .service
        .skills()
        .receipt(&session, f.project, req.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.core_instance, f.session.instance());
    assert!(!receipt.execution_available);
}
#[test]
fn scope_approval_disable_and_version_rollback_are_explicit_inert_intent() {
    let f = Fixture::new();
    let (one, _) = f.import(&package("scope"));
    let mut b = package("scope");
    b.sidecar.version = "2".into();
    let (two, _) = f.import(&b);
    let approve = f.scope_request(&one);
    f.service
        .skills()
        .change_scope(&f.session, &approve)
        .unwrap();
    let pin = f
        .service
        .skills()
        .selection_pin(&f.session, &f.scope(), &one, &target())
        .unwrap();
    assert!(!pin.effective_enabled);
    assert!(!pin.execution_available);
    let second = f.scope_request(&two);
    f.service
        .skills()
        .change_scope(&f.session, &second)
        .unwrap();
    assert!(f
        .service
        .skills()
        .selection_pin(&f.session, &f.scope(), &one, &target())
        .is_err());
    let rollback = f.scope_request(&one);
    f.service
        .skills()
        .change_scope(&f.session, &rollback)
        .unwrap();
    let disable = SkillScopeRequest {
        command_id: Uuid::new_v4(),
        scope: f.scope(),
        expected_registry_revision: f.rev(),
        desired_enabled: false,
        ..rollback
    };
    f.service
        .skills()
        .change_scope(&f.session, &disable)
        .unwrap();
    assert!(f
        .service
        .skills()
        .selection_pin(&f.session, &f.scope(), &one, &target())
        .is_err());
    let page = f
        .service
        .skills()
        .list(&f.session, &f.scope(), None, 0, 16)
        .unwrap();
    assert_eq!(page.approvals.len(), 1);
    assert!(!page.approvals[0].desired_enabled);
    assert_eq!(page.approvals[0].generation, 4);
}
#[test]
fn no_mutation_lifetime_cap_and_stale_approval_inspection_rejects() {
    let f = Fixture::new();
    let dependency = package("toggle-dependency");
    let mut parent = package("toggle");
    parent.sidecar.dependencies.push(SkillDependency::Skill {
        reference: decoded(&dependency).reference,
    });
    let (r, _) = f.import(&parent);
    let stale = f.scope_request(&r);
    f.import(&dependency);
    assert!(f.service.skills().change_scope(&f.session, &stale).is_err());
    let mut changed = stale;
    changed.expected_registry_revision = f.rev();
    assert!(f
        .service
        .skills()
        .change_scope(&f.session, &changed)
        .is_err());
    for _ in 0..65 {
        let a = f.scope_request(&r);
        f.service.skills().change_scope(&f.session, &a).unwrap();
        let d = SkillScopeRequest {
            command_id: Uuid::new_v4(),
            scope: f.scope(),
            expected_registry_revision: f.rev(),
            desired_enabled: false,
            ..a
        };
        f.service.skills().change_scope(&f.session, &d).unwrap();
    }
    assert_eq!(f.rev(), 132);
}
#[test]
fn export_reimport_preserves_identity_without_approval_or_test_state() {
    let f = Fixture::new();
    let (r, _) = f.import(&package("portable"));
    let a = f.scope_request(&r);
    f.service.skills().change_scope(&f.session, &a).unwrap();
    let export = f
        .service
        .skills()
        .export(&f.session, &f.scope(), &r, &f.blobs)
        .unwrap();
    assert!(!export.content.contains("desiredEnabled"));
    let other = f.register("other");
    f.select(other);
    let scope = SkillScope {
        expected_project_id: other,
        expected_project_revision: f.scope().expected_project_revision,
    };
    let p = f
        .service
        .skills()
        .preview_import(&f.session, &scope, export.content.as_bytes())
        .unwrap();
    assert_eq!(p.view().reference, r);
    let req = SkillImportRequest {
        command_id: Uuid::new_v4(),
        scope: scope.clone(),
        expected_registry_revision: 0,
        preview_id: p.view().preview_id,
        input_hash: p.view().input_hash,
        reference: r,
    };
    f.service
        .skills()
        .commit_import(&f.session, &req, Some(&p), &f.blobs)
        .unwrap();
    assert!(f
        .service
        .skills()
        .list(&f.session, &scope, None, 0, 16)
        .unwrap()
        .approvals
        .is_empty());
}
#[test]
fn same_name_version_different_hash_remain_separate_and_duplicate_bytes_keep_origin() {
    let f = Fixture::new();
    let b = package("collision");
    let (one, origin) = f.import(&b);
    let (_, again) = f.import(&b);
    assert_ne!(origin.command_id, again.command_id);
    let mut b = b;
    b.files[0].data_base64 = STANDARD.encode(b"different");
    let (two, _) = f.import(&b);
    assert_ne!(one.bundle_hash, two.bundle_hash);
    let page = f
        .service
        .skills()
        .list(&f.session, &f.scope(), None, 0, 16)
        .unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(
        page.items
            .iter()
            .find(|v| v.reference == one)
            .unwrap()
            .import_source,
        origin.source
    );
}
#[test]
fn dependency_resolution_is_exact_and_transitive_native_facts_are_unverified() {
    let f = Fixture::new();
    let leaf = package("leaf");
    let leaf_ref = decoded(&leaf).reference;
    let mut child = package("child");
    child.sidecar.dependencies.push(SkillDependency::Skill {
        reference: leaf_ref.clone(),
    });
    let (child_ref, _) = f.import(&child);
    let mut parent = package("parent");
    parent.sidecar.dependencies = vec![
        SkillDependency::Skill {
            reference: child_ref.clone(),
        },
        SkillDependency::Tool {
            name: "python3".into(),
            constraint: ">=3.10".into(),
        },
        SkillDependency::Runtime {
            provider: SkillProvider::Codex,
            constraint: "pinned".into(),
        },
        SkillDependency::AuthenticatedMcp {
            server: "local-review".into(),
            capabilities: vec!["read".into()],
        },
    ];
    parent.sidecar.native_only = Some(SkillProvider::Claude);
    let (r, _) = f.import(&parent);
    let before = f.inspect(&r);
    assert!(before
        .blockers
        .iter()
        .any(|b| b == "missingExactDependency"));
    assert_eq!(
        before.compatibility,
        SkillCompatibility::NativeTargetUnavailable
    );
    assert!(before
        .facts
        .iter()
        .any(|f| f.code == "authenticatedMcpDependency" && f.basis == SkillFactBasis::Declared));
    let mut wrong = leaf.clone();
    wrong.files[0].mode = 0o600;
    f.import(&wrong);
    assert!(f
        .inspect(&r)
        .blockers
        .iter()
        .any(|b| b == "missingExactDependency"));
    f.import(&leaf);
    let after = f.inspect(&r);
    assert!(!after.blockers.iter().any(|b| b == "missingExactDependency"));
    assert_eq!(after.resolved_dependencies.len(), 2);
    assert_ne!(before.inspection_digest, after.inspection_digest);
    assert!(!after.effective_enabled);
}
fn graph_record(n: usize) -> StoredVersion {
    let mut d = decoded(&package(&format!("graph-{n}")));
    d.reference.bundle_hash = format!("{n:064x}");
    StoredVersion {
        reference: d.reference,
        sidecar: d.bundle.sidecar,
        blob: BlobRef {
            hash: sha(&d.canonical),
            size: d.canonical.len() as u64,
        },
        file_count: 1,
        raw_bytes: 1,
        classes: BTreeSet::from([SkillFileClass::Instruction]),
        unverified_path_portability: false,
        import_command: Uuid::new_v4(),
        import_revision: 1,
    }
}
#[test]
fn pure_graph_cycle_and_depth_bounds_report_explicit_blockers() {
    // Synthetic graph only: no fake content hash is accepted into a Store import.
    let mut a = graph_record(1);
    let mut b = graph_record(2);
    a.sidecar.dependencies.push(SkillDependency::Skill {
        reference: b.reference.clone(),
    });
    b.sidecar.dependencies.push(SkillDependency::Skill {
        reference: a.reference.clone(),
    });
    let root = a.reference.clone();
    let mut map = BTreeMap::from([
        (root.bundle_hash.clone(), a),
        (b.reference.bundle_hash.clone(), b),
    ]);
    let out = inspection::inspect_graph(&map, &root, &target()).unwrap();
    assert!(out.blockers.iter().any(|b| b == "dependencyCycle"));
    map.clear();
    for i in 1..=20 {
        let mut r = graph_record(i);
        if i < 20 {
            r.sidecar.dependencies.push(SkillDependency::Skill {
                reference: graph_record(i + 1).reference,
            });
        }
        map.insert(r.reference.bundle_hash.clone(), r);
    }
    let out = inspection::inspect_graph(&map, &root, &target()).unwrap();
    assert!(out.blockers.iter().any(|b| b == "dependencyDepthLimit"));
    assert!(out.graph_nodes <= 17);
}
#[test]
fn pure_graph_nodes_edges_and_wrong_label_alias_are_bounded() {
    let mut records = (1..=80)
        .map(|i| {
            let r = graph_record(i);
            (r.reference.bundle_hash.clone(), r)
        })
        .collect::<BTreeMap<_, _>>();
    let root = graph_record(1).reference;
    for i in 1..=4 {
        let deps = ((i * 16)..(i * 16 + 16))
            .map(|n| SkillDependency::Skill {
                reference: graph_record(n).reference,
            })
            .collect();
        records
            .get_mut(&format!("{i:064x}"))
            .unwrap()
            .sidecar
            .dependencies = deps;
    }
    records
        .get_mut(&root.bundle_hash)
        .unwrap()
        .sidecar
        .dependencies
        .extend((2..=4).map(|i| SkillDependency::Skill {
            reference: graph_record(i).reference,
        }));
    let out = inspection::inspect_graph(&records, &root, &target()).unwrap();
    assert!(out.blockers.iter().any(|b| b == "dependencyNodeLimit"));
    assert_eq!(out.graph_nodes, 64);
    let mut records = (1..=20)
        .map(|i| {
            let mut r = graph_record(i);
            r.sidecar.dependencies = (1..=20)
                .map(|j| SkillDependency::Skill {
                    reference: graph_record(j).reference,
                })
                .collect();
            (r.reference.bundle_hash.clone(), r)
        })
        .collect::<BTreeMap<_, _>>();
    let out = inspection::inspect_graph(&records, &root, &target()).unwrap();
    assert_eq!(out.graph_edges, 256);
    assert!(out.blockers.iter().any(|b| b == "dependencyEdgeLimit"));
    let mut wrong = root.clone();
    wrong.name = "wrong-name".into();
    records
        .get_mut(&root.bundle_hash)
        .unwrap()
        .sidecar
        .dependencies = vec![SkillDependency::Skill { reference: wrong }];
    assert!(inspection::inspect_graph(&records, &root, &target())
        .unwrap()
        .blockers
        .iter()
        .any(|b| b == "missingExactDependency"));
}
#[test]
fn rollback_deleted_head_or_later_orphan_event_fail_closed() {
    let f = Fixture::new();
    f.import(&package("one"));
    let key = format!("skill-registry:{}", f.project);
    let old = f.service.store.load_projection(&key).unwrap();
    f.import(&package("two"));
    OLD.with_borrow_mut(|p| *p = Some(old));
    assert!(f
        .service
        .skills()
        .list(&f.session, &f.scope(), None, 0, 16)
        .is_err());
    OLD.with_borrow_mut(|p| *p = Some(None));
    assert!(f
        .service
        .skills()
        .list(&f.session, &f.scope(), None, 0, 16)
        .is_err());
    OLD.with_borrow_mut(|p| *p = None);
    f.service
        .store
        .commit(
            "skills-orphan-test",
            0,
            "skills-orphan-test",
            &serde_json::json!({}),
            &[NewEvent::new(
                key,
                "skillRegistryChanged",
                serde_json::json!({"orphan":true}),
            )],
        )
        .unwrap();
    assert!(f
        .service
        .skills()
        .list(&f.session, &f.scope(), None, 0, 16)
        .is_err());
}
#[test]
fn pagination_requires_exact_revision_and_current_selection() {
    let f = Fixture::new();
    for n in 0..3 {
        f.import(&package(&format!("page-{n}")));
    }
    let p = f
        .service
        .skills()
        .list(&f.session, &f.scope(), None, 0, 2)
        .unwrap();
    assert_eq!(p.next_after, Some(2));
    assert!(f
        .service
        .skills()
        .list(&f.session, &f.scope(), None, 2, 2)
        .is_err());
    assert_eq!(
        f.service
            .skills()
            .list(&f.session, &f.scope(), Some(3), 2, 2)
            .unwrap()
            .items
            .len(),
        1
    );
    f.import(&package("late"));
    assert!(f
        .service
        .skills()
        .list(&f.session, &f.scope(), Some(3), 2, 2)
        .is_err());
}

#[test]
fn corrupt_blob_rejects_export_without_fallback_but_does_not_claim_native_inspection() {
    let f = Fixture::new();
    let (r, _) = f.import(&package("blob"));
    let saved = read_head(&f.service.store, f.project).unwrap().unwrap();
    let record = exact(&saved.head, &r).unwrap();
    let path = f
        .dir
        .path()
        .join("blobs")
        .join(format!("{}.blob", record.blob.hash));
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(path, bytes).unwrap();
    assert!(f
        .service
        .skills()
        .export(&f.session, &f.scope(), &r, &f.blobs)
        .is_err());
    let report = f.inspect(&r);
    assert!(report
        .facts
        .iter()
        .any(|v| v.code == "authenticatedImportManifest"
            && v.detail.contains("no current filesystem observation")));
    assert!(!report.execution_available);
}
#[test]
fn original_import_receipt_cannot_be_relabelled_or_replaced_by_later_duplicate() {
    let f = Fixture::new();
    let b = package("origin");
    let (r, _) = f.import(&b);
    let (_, later) = f.import(&b);
    let saved = read_head(&f.service.store, f.project).unwrap().unwrap();
    let mut record = exact(&saved.head, &r).unwrap().clone();
    record.import_command = later.command_id;
    record.import_revision = later.registry_revision;
    assert!(version_receipt(&f.service.store, &saved.head, &record).is_err());
    record.import_command = Uuid::new_v4();
    assert!(version_receipt(&f.service.store, &saved.head, &record).is_err());
    let mut record = exact(&saved.head, &r).unwrap().clone();
    record.unverified_path_portability = !record.unverified_path_portability;
    assert!(version_receipt(&f.service.store, &saved.head, &record).is_err());
}
#[test]
fn bounded_versions_reject_without_eviction_and_disable_remains_possible() {
    let f = Fixture::new();
    let mut first = None;
    for n in 0..VERSIONS {
        let (r, _) = f.import(&package(&format!("bounded-{n}")));
        if first.is_none() {
            first = Some(r);
        }
    }
    let p = f.preview(&package("overflow"));
    let req = f.request(&p);
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &req, Some(&p), &f.blobs)
        .is_err());
    assert_eq!(f.rev(), VERSIONS as u64);
    let first = first.unwrap();
    let enable = f.scope_request(&first);
    f.service
        .skills()
        .change_scope(&f.session, &enable)
        .unwrap();
    let disable = SkillScopeRequest {
        command_id: Uuid::new_v4(),
        scope: f.scope(),
        expected_registry_revision: f.rev(),
        desired_enabled: false,
        ..enable
    };
    f.service
        .skills()
        .change_scope(&f.session, &disable)
        .unwrap();
    assert_eq!(
        f.service
            .skills()
            .list(&f.session, &f.scope(), None, 0, 16)
            .unwrap()
            .total,
        VERSIONS
    );
}
#[test]
fn scope_lost_ack_is_exact_and_does_not_repeat_generation() {
    let f = Fixture::new();
    let (r, _) = f.import(&package("scope-ack"));
    let request = f.scope_request(&r);
    LOST.set(true);
    assert!(f
        .service
        .skills()
        .change_scope(&f.session, &request)
        .is_err());
    let recovered = f
        .service
        .skills()
        .change_scope(&f.session, &request)
        .unwrap();
    assert!(recovered.duplicate);
    assert_eq!(recovered.registry_revision, 2);
    let page = f
        .service
        .skills()
        .list(&f.session, &f.scope(), None, 0, 16)
        .unwrap();
    assert_eq!(page.approvals[0].generation, 1);
    let mut changed = request;
    changed.desired_enabled = false;
    assert!(f
        .service
        .skills()
        .change_scope(&f.session, &changed)
        .is_err());
}
#[test]
fn overlay_is_separate_exact_immutable_dependency_and_does_not_mutate_base() {
    let f = Fixture::new();
    let (base, _) = f.import(&package("base"));
    let before = f
        .service
        .skills()
        .export(&f.session, &f.scope(), &base, &f.blobs)
        .unwrap();
    let mut overlay = package("overlay");
    overlay.sidecar.overlay_base = Some(base.clone());
    let (r, _) = f.import(&overlay);
    let report = f.inspect(&r);
    assert_eq!(report.resolved_dependencies, vec![base.clone()]);
    assert_eq!(
        f.service
            .skills()
            .export(&f.session, &f.scope(), &base, &f.blobs)
            .unwrap(),
        before
    );
    let approval = f.scope_request(&r);
    f.service
        .skills()
        .change_scope(&f.session, &approval)
        .unwrap();
    let pin = f
        .service
        .skills()
        .selection_pin(&f.session, &f.scope(), &r, &target())
        .unwrap();
    assert_eq!(pin.overlay_base, Some(base));
    assert_eq!(pin.project_id, f.project);
    assert_eq!(pin.scope_command_id, approval.command_id);
    assert_eq!(
        pin.scope_approval_inspection_digest,
        approval.inspection_digest
    );
    assert_eq!(pin.inspection_digest, approval.inspection_digest);
    assert!(!pin.execution_available);
}
#[test]
fn reopen_preserves_original_facts_but_not_current_core_authority() {
    let f = Fixture::new();
    let (r, receipt) = f.import(&package("reopen"));
    let original_scope = f.scope();
    let service =
        CoordinatorService::new(Store::open(f.dir.path().join("skills.db"), &[86; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let recovered = service
        .skills()
        .receipt(&session, f.project, receipt.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.source, receipt.source);
    assert_eq!(recovered.core_instance, f.session.instance());
    assert!(!recovered.execution_available);
    assert!(f
        .service
        .skills()
        .inspect(&f.session, &original_scope, &r, &target())
        .is_err());
    let scope = SkillScope {
        expected_project_id: f.project,
        expected_project_revision: service.project_catalog(&session).unwrap().project_revision,
    };
    let exported = service
        .skills()
        .export(&session, &scope, &r, &f.blobs)
        .unwrap();
    assert_eq!(
        decoded(&serde_json::from_str(&exported.content).unwrap()).reference,
        r
    );
}
#[test]
fn colon_and_component_whitespace_roundtrip_with_portability_unknown() {
    let f = Fixture::new();
    let mut b = package("posix-paths");
    b.files.extend([
        file("foo:bar", SkillFileClass::Asset, 0o600, b"colon"),
        file(
            " leading/trailing ",
            SkillFileClass::Reference,
            0o644,
            b"spaces",
        ),
    ]);
    let (r, _) = f.import(&b);
    let out = f
        .service
        .skills()
        .export(&f.session, &f.scope(), &r, &f.blobs)
        .unwrap();
    let got: PortableSkillBundle = serde_json::from_str(&out.content).unwrap();
    for path in ["foo:bar", " leading/trailing "] {
        assert!(got.files.iter().any(|v| v.path == path));
    }
    assert!(f
        .inspect(&r)
        .blockers
        .iter()
        .any(|b| b == "pathPortabilityUnverified"));
}
#[test]
fn approve_then_inspect_keeps_semantic_digest_and_updates_freshness() {
    let f = Fixture::new();
    let (r, _) = f.import(&package("stable"));
    let before = f.inspect(&r);
    let a = f.scope_request(&r);
    f.service.skills().change_scope(&f.session, &a).unwrap();
    let after = f.inspect(&r);
    assert_eq!(before.inspection_digest, after.inspection_digest);
    assert_eq!(after.registry_revision, before.registry_revision + 1);
    f.import(&package("unrelated"));
    assert_eq!(f.inspect(&r).inspection_digest, before.inspection_digest);
}
#[test]
fn byte_work_releases_gate_and_scope_change_rejects_preview_and_export() {
    let f = Fixture::new();
    let other = f.register("byte-other");
    f.select(f.project);
    let (r, _) = f.import(&package("export"));
    let scope = f.scope();
    AFTER_SWITCH.set(Some(other));
    assert!(f
        .service
        .skills()
        .preview_import(
            &f.session,
            &scope,
            &serde_json::to_vec(&package("late-preview")).unwrap()
        )
        .is_err());
    assert!(AFTER_SWITCH.get().is_none());
    f.select(f.project);
    let scope = f.scope();
    AFTER_SWITCH.set(Some(other));
    assert!(f
        .service
        .skills()
        .export(&f.session, &scope, &r, &f.blobs)
        .is_err());
    assert!(AFTER_SWITCH.get().is_none());
}
#[test]
fn scope_change_after_content_preparation_leaves_no_blob_receipt_or_automatic_retry() {
    let f = Fixture::new();
    let other = f.register("blob-other");
    f.select(f.project);
    let p = f.preview(&package("staged"));
    let req = f.request(&p);
    let path = f
        .dir
        .path()
        .join("blobs")
        .join(format!("{}.blob", sha(&p.decoded.canonical)));
    AFTER_SWITCH.set(Some(other));
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &req, Some(&p), &f.blobs)
        .is_err());
    assert!(AFTER_SWITCH.get().is_none());
    assert!(!path.exists());
    assert!(f
        .service
        .skills()
        .receipt(&f.session, f.project, req.command_id)
        .unwrap()
        .is_none());
    f.select(f.project);
    assert_eq!(f.rev(), 0);
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &req, Some(&p), &f.blobs)
        .is_err());
    assert!(!path.exists());
}
#[test]
fn original_scope_receipt_is_required_after_unrelated_import_and_relabel_rejects() {
    let f = Fixture::new();
    let (r, _) = f.import(&package("scope-proof"));
    let a = f.scope_request(&r);
    f.service.skills().change_scope(&f.session, &a).unwrap();
    f.import(&package("later"));
    let saved = read_head(&f.service.store, f.project).unwrap().unwrap();
    let approval = saved.head.approvals.values().next().unwrap();
    let mut corrupt = approval.clone();
    corrupt.generation += 1;
    assert!(approval_receipt(&f.service.store, &saved.head, &corrupt).is_err());
    let mut corrupt = approval.clone();
    corrupt.inspection_digest = "a".repeat(64);
    assert!(approval_receipt(&f.service.store, &saved.head, &corrupt).is_err());
    let mut corrupt = approval.clone();
    corrupt.desired_enabled = false;
    assert!(approval_receipt(&f.service.store, &saved.head, &corrupt).is_err());
    MISSING_RECEIPT.set(Some(a.command_id));
    assert!(f
        .service
        .skills()
        .selection_pin(&f.session, &f.scope(), &r, &target())
        .is_err());
    assert!(f
        .service
        .skills()
        .list(&f.session, &f.scope(), None, 0, 16)
        .is_err());
    MISSING_RECEIPT.set(None);
    let pin = f
        .service
        .skills()
        .selection_pin(&f.session, &f.scope(), &r, &target())
        .unwrap();
    assert_eq!(pin.project_id, f.project);
    assert_eq!(pin.scope_command_id, a.command_id);
    assert!(!pin.execution_available);
}

fn approve_conversation(f: &Fixture, reference: &SkillVersionRef) -> SkillScopeRequest {
    let target = SkillTarget {
        provider: SkillProvider::Codex,
        role: SkillRole::Conversation,
    };
    let report = f
        .service
        .skills()
        .inspect(&f.session, &f.scope(), reference, &target)
        .unwrap();
    let request = SkillScopeRequest {
        command_id: Uuid::new_v4(),
        scope: f.scope(),
        expected_registry_revision: f.rev(),
        reference: reference.clone(),
        target,
        inspection_digest: report.inspection_digest,
        desired_enabled: true,
    };
    f.service
        .skills()
        .change_scope(&f.session, &request)
        .unwrap();
    request
}
#[test]
fn conversation_skill_requires_exact_approval_and_preserves_original_project() {
    let f = Fixture::new();
    let (reference, _) = f.import(&package("conversation"));
    let writer = f
        .service
        .reserve_direct_chat_writer(
            &f.session,
            f.project,
            f.scope().expected_project_revision,
            Uuid::new_v4(),
        )
        .unwrap();
    assert!(f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Codex,
            &f.blobs
        )
        .is_err());
    let approval = approve_conversation(&f, &reference);
    let prepared = f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Codex,
            &f.blobs,
        )
        .unwrap();
    assert!(prepared.instruction_text.contains("Review the project."));
    assert_eq!(
        prepared.instruction_sha256,
        sha(prepared.instruction_text.as_bytes())
    );
    assert_eq!(prepared.scope_command_id, approval.command_id);
    assert!(f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Claude,
            &f.blobs
        )
        .is_err());
    let disable = SkillScopeRequest {
        command_id: Uuid::new_v4(),
        expected_registry_revision: f.rev(),
        desired_enabled: false,
        ..approval
    };
    f.service
        .skills()
        .change_scope(&f.session, &disable)
        .unwrap();
    assert!(f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Codex,
            &f.blobs
        )
        .is_err());
    approve_conversation(&f, &reference);
    f.register("other-project");
    let prepared = f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Codex,
            &f.blobs,
        )
        .unwrap();
    assert_eq!(prepared.project_id, f.project);
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
    assert!(f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Codex,
            &f.blobs
        )
        .is_err());
}
#[test]
fn conversation_skill_dependencies_require_individual_approval_and_scripts_reject() {
    let f = Fixture::new();
    let (dependency, _) = f.import(&package("dependency"));
    let mut b = package("dependent");
    b.sidecar.dependencies.push(SkillDependency::Skill {
        reference: dependency.clone(),
    });
    let (reference, _) = f.import(&b);
    approve_conversation(&f, &reference);
    let writer = f
        .service
        .reserve_direct_chat_writer(
            &f.session,
            f.project,
            f.scope().expected_project_revision,
            Uuid::new_v4(),
        )
        .unwrap();
    assert!(f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Codex,
            &f.blobs
        )
        .is_err());
    approve_conversation(&f, &dependency);
    let resolved = f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Codex,
            &f.blobs,
        )
        .unwrap();
    assert_eq!(resolved.dependency_versions, vec![dependency]);
    let mut scripted = package("scripts");
    scripted.files.push(file(
        "scripts/check.sh",
        SkillFileClass::Script,
        0o755,
        b"exit 0\n",
    ));
    let (reference, _) = f.import(&scripted);
    approve_conversation(&f, &reference);
    assert!(f
        .service
        .skills()
        .prepare_conversation_skill(
            &f.session,
            &writer,
            &reference,
            SkillProvider::Codex,
            &f.blobs
        )
        .is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
}
