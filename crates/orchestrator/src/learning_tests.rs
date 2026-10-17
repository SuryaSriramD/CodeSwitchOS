use super::*;
use crate::{
    project_history::*,
    service::projects::{OpenProjectRequest, ProjectOpenOperation},
    skills::*,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::cell::{Cell, RefCell};
thread_local! {
    static FAULT:Cell<Option<&'static str>>=const{Cell::new(None)};
    static SWITCH:Cell<Option<(&'static str,Uuid)>>=const{Cell::new(None)};
    static OLD:RefCell<Option<Option<codeswitch_storage::Projection>>>=const{RefCell::new(None)};
    static CHANGE_HISTORY:Cell<bool>=const{Cell::new(false)};
    static AFTER_PUT_BARRIER:RefCell<Option<std::sync::Arc<StageBarrier>>>=const{RefCell::new(None)};
}
pub(super) fn point(name: &str) -> Result<()> {
    if FAULT.get() == Some(name) {
        FAULT.set(None);
        return Err(Error::Persistence(format!("injected {name}")));
    }
    Ok(())
}
pub(super) fn after_work(
    service: &CoordinatorService,
    session: &CoreSession,
    name: &str,
) -> Result<()> {
    point(name)?;
    lifecycle::after_work(service, name)?;
    if name == "afterPut" {
        if let Some(barrier) = AFTER_PUT_BARRIER.with_borrow_mut(|value| value.take()) {
            barrier
                .arrivals
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            barrier.wait.wait();
        }
    }
    if SWITCH.get().is_some_and(|(at, _)| at == name) {
        let (_, project) = SWITCH.take().unwrap();
        let c = service.project_catalog(session)?;
        service.open_project_fixture(
            session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: c.selected_project_id,
                expected_project_revision: c.project_revision,
                expected_catalog_revision: c.revision,
                operation: ProjectOpenOperation::Select {
                    project_id: project,
                },
            },
        )?;
    }
    if name == "afterPut" && CHANGE_HISTORY.replace(false) {
        let project = service
            .project_catalog(session)?
            .selected_project_id
            .unwrap();
        let key = format!("project.history.v1.{project}");
        if let Some(p) = service.store.load_projection(&key).map_err(persist)? {
            service
                .store
                .commit(&key, p.revision, &Uuid::new_v4().to_string(), &p.value, &[])
                .map_err(persist)?;
        }
    }
    Ok(())
}
pub(super) fn head_read(
    current: Option<codeswitch_storage::Projection>,
) -> Option<codeswitch_storage::Projection> {
    OLD.with_borrow_mut(|old| old.take()).unwrap_or(current)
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
        let service = CoordinatorService::new(
            Store::open(dir.path().join("learning.db"), &[91; 32]).unwrap(),
        );
        let session = service.begin_execution_lifecycle().unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[91; 32]).unwrap();
        let mut f = Self {
            dir,
            service,
            session,
            blobs,
            project: Uuid::nil(),
        };
        f.project = f.register("first");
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
    fn select(&self, project: Uuid) {
        let c = self.service.project_catalog(&self.session).unwrap();
        self.service
            .open_project_fixture(
                &self.session,
                &OpenProjectRequest {
                    command_id: Uuid::new_v4().to_string(),
                    expected_project_id: c.selected_project_id,
                    expected_project_revision: c.project_revision,
                    expected_catalog_revision: c.revision,
                    operation: ProjectOpenOperation::Select {
                        project_id: project,
                    },
                },
            )
            .unwrap();
    }
    fn scope(&self) -> LearningScope {
        LearningScope {
            expected_project_id: self.project,
            expected_project_revision: self
                .service
                .project_catalog(&self.session)
                .unwrap()
                .project_revision,
        }
    }
    fn skill_scope(&self) -> SkillScope {
        let s = self.scope();
        SkillScope {
            expected_project_id: s.expected_project_id,
            expected_project_revision: s.expected_project_revision,
        }
    }
    fn evidence(&self) -> LearningEvidenceRequest {
        let scope = self.scope();
        let p = self.service.preview_project_history(
            &self.session,
            &HistoryPreviewRequest {
                expected_project_id: self.project,
                expected_project_revision: scope.expected_project_revision,
                format: HistoryInputFormat::Text,
                file_name: "evidence.txt".into(),
                content: "User observed: the documented local build requires a generated manifest. This is imported historical evidence, not a runtime result.".into(),
            },
        ).unwrap();
        let v = p.view();
        let head = self
            .service
            .get_project_history(
                &self.session,
                &HistoryListRequest {
                    expected_project_id: self.project,
                    expected_project_revision: scope.expected_project_revision,
                    expected_history_revision: None,
                    after: 0,
                    limit: 16,
                },
            )
            .unwrap();
        let r = HistoryImportRequest {
            command_id: Uuid::new_v4(),
            expected_project_id: self.project,
            expected_project_revision: scope.expected_project_revision,
            expected_history_revision: head.history_revision,
            preview_id: v.preview_id,
            preview_digest: v.preview_digest,
            document_ids: vec![v.documents[0].document_id],
        };
        self.service
            .import_project_history(&self.session, &r, Some(&p), &self.blobs)
            .unwrap();
        let read = self
            .service
            .read_project_history(
                &self.session,
                &HistoryReadRequest {
                    expected_project_id: self.project,
                    expected_project_revision: scope.expected_project_revision,
                    conversation_id: v.documents[0].document_id,
                    raw_hash: v.documents[0].raw_hash.clone(),
                    after: 0,
                    limit: 1,
                },
                &self.blobs,
            )
            .unwrap();
        LearningEvidenceRequest::ImportedHistorySection {
            pin: read.sections[0].pin.clone(),
        }
    }
    fn draft(&self) -> LearningDraft {
        LearningDraft {
            scope: self.scope(),
            proposal_id: Uuid::new_v4(),
            expected_version: 0,
            previous: None,
            title: "Build manifest note".into(),
            rationale: "Retain this imported observation for later evaluation.".into(),
            confidence_basis_points: 6500,
            risk: LearningRisk::Low,
            content: LearningContent::MemoryAdd {
                text: "Check whether the generated manifest is required before the local build."
                    .into(),
            },
            evidence: vec![self.evidence()],
        }
    }
    fn prepare(&self, d: &LearningDraft) -> PreparedLearningProposal {
        self.service
            .learning()
            .prepare_user(&self.session, d, None, &self.blobs)
            .unwrap()
    }
    fn request(&self, p: &PreparedLearningProposal) -> StageLearningRequest {
        let v = p.view();
        StageLearningRequest {
            command_id: Uuid::new_v4(),
            scope: p.scope.clone(),
            preview_id: v.preview_id,
            expected_version: v.reference.version - 1,
            reference: v.reference,
        }
    }
    fn stage(&self, p: &PreparedLearningProposal) -> LearningReceipt {
        self.service
            .learning()
            .stage_user(&self.session, &self.request(p), Some(p), &self.blobs)
            .unwrap()
    }
    fn skill(&self, b: &PortableSkillBundle) -> PreparedSkillImport {
        self.service
            .skills()
            .preview_import(
                &self.session,
                &self.skill_scope(),
                &serde_json::to_vec(b).unwrap(),
            )
            .unwrap()
    }
    fn import_skill(&self, b: &PortableSkillBundle) -> SkillVersionRef {
        let p = self.skill(b);
        let v = p.view();
        let rev = self
            .service
            .skills()
            .list(&self.session, &self.skill_scope(), None, 0, 16)
            .unwrap()
            .registry_revision;
        self.service
            .skills()
            .commit_import(
                &self.session,
                &SkillImportRequest {
                    command_id: Uuid::new_v4(),
                    scope: self.skill_scope(),
                    expected_registry_revision: rev,
                    preview_id: v.preview_id,
                    input_hash: v.input_hash,
                    reference: v.reference.clone(),
                },
                Some(&p),
                &self.blobs,
            )
            .unwrap();
        v.reference
    }
    fn inspect(&self, r: &LearningCandidateRef) -> LearningInspection {
        self.service
            .learning()
            .inspect(&self.session, r, &self.blobs)
            .unwrap()
    }
    fn remove_blob(&self, b: &BlobRef) {
        let p = self
            .dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", b.hash));
        assert!(p.is_file(), "fixture blob path");
        std::fs::remove_file(p).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        FAULT.set(None);
        SWITCH.set(None);
        OLD.with_borrow_mut(|v| *v = None);
        CHANGE_HISTORY.set(false);
    }
}
fn package(version: &str, bytes: &[u8]) -> PortableSkillBundle {
    PortableSkillBundle {
        format: "codeswitchos.skill.v1".into(),
        sidecar: SkillSidecar {
            namespace: "learning-fixture".into(),
            name: "build".into(),
            version: version.into(),
            origin: "User submitted candidate".into(),
            license: "MIT".into(),
            entrypoints: vec!["SKILL.md".into()],
            dependencies: vec![],
            declared_permissions: vec![],
            native_only: None,
            overlay_base: None,
        },
        files: vec![
            SkillBundleFile {
                path: "SKILL.md".into(),
                class: SkillFileClass::Instruction,
                mode: 0o640,
                data_base64: STANDARD
                    .encode(b"# Proposed build procedure\nRead the generated manifest."),
            },
            SkillBundleFile {
                path: "assets/input.bin".into(),
                class: SkillFileClass::Asset,
                mode: 0o600,
                data_base64: STANDARD.encode(bytes),
            },
        ],
    }
}
fn procedure() -> LearningProcedure {
    LearningProcedure {
        applicability: "Projects with generated manifests".into(),
        preconditions: vec!["Review the repository conventions".into()],
        inputs: vec!["Selected source tree".into()],
        outputs: vec!["Reviewed build result".into()],
        steps: vec!["Inspect manifest configuration".into()],
        verification: vec!["Use separately approved checks".into()],
        failure_handling: vec!["Stop and report uncertainty".into()],
        rollback: vec!["Keep the original version".into()],
    }
}
fn next(d: &LearningDraft, r: &LearningReceipt) -> LearningDraft {
    let mut d = d.clone();
    d.expected_version = r.request.reference.version;
    d.previous = Some(r.request.reference.clone());
    d.content = LearningContent::MemoryAdd {
        text: "Revised proposed fact with original evidence retained.".into(),
    };
    d
}
#[test]
fn learning_memory_stages_exact_bytes_sources_and_user_authorship() {
    let f = Fixture::new();
    let d = f.draft();
    let p = f.prepare(&d);
    let r = f.stage(&p);
    let i = f.inspect(&r.request.reference);
    assert_eq!(i.candidate.as_ref(), Some(&p.view.candidate));
    assert_eq!(i.candidate_bytes, LearningAvailability::Intact);
    assert_eq!(i.evidence[0].availability, LearningAvailability::Intact);
    assert_eq!(i.candidate.unwrap().author.kind, LearningAuthorKind::User);
    assert!(
        !r.active && !r.promotion_available && !r.evaluation_available && !r.inference_available
    );
    assert_eq!(r.state, LearningState::StagedUnevaluated);
}
#[test]
fn learning_revisions_keep_original_candidate_and_exact_lineage() {
    let f = Fixture::new();
    let d = f.draft();
    let p = f.prepare(&d);
    let first = f.stage(&p);
    let second = f.stage(&f.prepare(&next(&d, &first)));
    assert_ne!(
        first.request.reference.candidate_digest,
        second.request.reference.candidate_digest
    );
    assert_eq!(
        f.inspect(&first.request.reference).candidate,
        Some(p.view.candidate)
    );
    assert_eq!(second.previous, Some(first.request.reference.clone()));
    let h = f
        .service
        .learning()
        .history(&f.session, f.project, d.proposal_id, None, 1)
        .unwrap();
    assert_eq!(
        h.items[0],
        LearningReceipt {
            duplicate: true,
            ..second
        }
    );
    let h = f
        .service
        .learning()
        .history(&f.session, f.project, d.proposal_id, h.next_before, 1)
        .unwrap();
    assert_eq!(h.items[0].request, first.request);
    assert_eq!(h.next_before, None);
}
#[test]
fn learning_changed_previous_digest_and_missing_previous_are_rejected() {
    let f = Fixture::new();
    let d = f.draft();
    let first = f.stage(&f.prepare(&d));
    let mut d = next(&d, &first);
    d.previous.as_mut().unwrap().candidate_digest = "0".repeat(64);
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &d, None, &f.blobs)
        .is_err());
    d.previous = None;
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &d, None, &f.blobs)
        .is_err());
}
#[test]
fn learning_original_command_recovers_lost_ack_without_reimport() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let request = f.request(&p);
    FAULT.set(Some("afterCommit"));
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &request, Some(&p), &f.blobs)
        .is_err());
    let inv = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    let r = f
        .service
        .learning()
        .stage_user(&f.session, &request, None, &f.blobs)
        .unwrap();
    assert!(r.duplicate);
    assert_eq!(
        serde_json::to_value(inv).unwrap(),
        serde_json::to_value(
            f.service
                .store
                .project_deletion_inventory(&f.project.to_string())
                .unwrap()
        )
        .unwrap()
    );
}
#[test]
fn learning_changed_command_replay_is_rejected() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let r = f.stage(&p);
    let mut changed = r.request.clone();
    changed.reference.candidate_digest = "0".repeat(64);
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &changed, Some(&p), &f.blobs)
        .is_err());
    assert_eq!(
        f.service
            .learning()
            .receipt(&f.session, &r.request)
            .unwrap()
            .unwrap()
            .request,
        r.request
    );
}
#[test]
fn learning_missing_original_preparation_cannot_create_candidate() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let r = f.request(&p);
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &r, None, &f.blobs)
        .is_err());
    assert!(f
        .service
        .learning()
        .receipt(&f.session, &r)
        .unwrap()
        .is_none());
}
#[test]
fn learning_navigation_blocks_fresh_stage_but_preserves_exact_ack() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let r = f.stage(&p);
    let fresh = f.prepare(&next(&f.draft_for(&p), &r));
    f.register("other");
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &f.request(&fresh), Some(&fresh), &f.blobs)
        .is_err());
    assert!(
        f.service
            .learning()
            .stage_user(&f.session, &r.request, None, &f.blobs)
            .unwrap()
            .duplicate
    );
    assert_eq!(
        f.inspect(&r.request.reference).candidate_bytes,
        LearningAvailability::Intact
    );
}
impl Fixture {
    fn draft_for(&self, p: &PreparedLearningProposal) -> LearningDraft {
        let c = &p.view.candidate;
        LearningDraft {
            scope: p.scope.clone(),
            proposal_id: c.proposal_id,
            expected_version: c.version - 1,
            previous: c.previous.clone(),
            title: c.title.clone(),
            rationale: c.rationale.clone(),
            confidence_basis_points: c.confidence_basis_points,
            risk: c.risk,
            content: c.content.clone(),
            evidence: c.evidence.iter().map(evidence::request).collect(),
        }
    }
}
#[test]
fn learning_navigation_during_prepare_returns_no_retained_preview() {
    let f = Fixture::new();
    let d = f.draft();
    let other = f.register("other");
    f.select(f.project);
    let mut d = d;
    d.scope = f.scope();
    SWITCH.set(Some(("afterPrepareBytes", other)));
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &d, None, &f.blobs)
        .is_err());
}
#[test]
fn learning_navigation_after_put_leaves_no_candidate_receipt() {
    let f = Fixture::new();
    let d = f.draft();
    let other = f.register("other");
    f.select(f.project);
    let mut d = d;
    d.scope = f.scope();
    let p = f.prepare(&d);
    let request = f.request(&p);
    SWITCH.set(Some(("afterPut", other)));
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &request, Some(&p), &f.blobs)
        .is_err());
    assert!(f
        .service
        .learning()
        .receipt(&f.session, &request)
        .unwrap()
        .is_none());
    assert_eq!(f.blobs.get(&p.view.metadata).unwrap(), p.bytes);
}
#[test]
fn learning_new_core_rejects_old_preparation_and_old_session() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let request = f.request(&p);
    let session = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .learning()
        .stage_user(&session, &request, Some(&p), &f.blobs)
        .is_err());
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &request, Some(&p), &f.blobs)
        .is_err());
}
#[test]
fn learning_reopen_recovers_exact_original_receipt_and_bytes() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let r = f.stage(&p);
    let root = f.dir.path().to_path_buf();
    let store = Store::open(root.join("learning.db"), &[91; 32]).unwrap();
    let reopened = CoordinatorService::new(store);
    let session = reopened.begin_execution_lifecycle().unwrap();
    let ack = reopened
        .learning()
        .stage_user(&session, &r.request, None, &f.blobs)
        .unwrap();
    assert_eq!(ack.request, r.request);
    assert_eq!(ack.source, r.source);
    assert_eq!(
        reopened
            .learning()
            .inspect(&session, &r.request.reference, &f.blobs)
            .unwrap()
            .candidate,
        Some(p.view.candidate)
    );
}
#[test]
fn learning_skill_create_preserves_full_bundle_and_does_not_import_or_enable() {
    let f = Fixture::new();
    let mut d = f.draft();
    let original = package("1.0", &[0xff, 0, 1, 2]);
    let skill = f.skill(&original);
    d.content = LearningContent::SkillCreate {
        reference: skill.view().reference.clone(),
        procedure: procedure(),
    };
    let p = f
        .service
        .learning()
        .prepare_user(&f.session, &d, Some(&skill), &f.blobs)
        .unwrap();
    let r = f.stage(&p);
    let i = f.inspect(&r.request.reference);
    assert_eq!(i.proposed_bundle_bytes, Some(LearningAvailability::Intact));
    let bytes = f
        .blobs
        .get(i.receipt.proposed_bundle.as_ref().unwrap())
        .unwrap();
    let restored: PortableSkillBundle = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored, original);
    let registry = f
        .service
        .skills()
        .list(&f.session, &f.skill_scope(), None, 0, 16)
        .unwrap();
    assert_eq!(registry.total, 0);
    assert!(registry.approvals.is_empty());
}
#[test]
fn learning_skill_patch_binds_original_import_and_preserves_baseline() {
    let f = Fixture::new();
    let baseline = f.import_skill(&package("1.0", b"old"));
    let mut d = f.draft();
    let skill = f.skill(&package("2.0", b"new"));
    d.content = LearningContent::SkillPatch {
        baseline: baseline.clone(),
        reference: skill.view().reference,
        procedure: procedure(),
    };
    let p = f
        .service
        .learning()
        .prepare_user(&f.session, &d, Some(&skill), &f.blobs)
        .unwrap();
    let r = f.stage(&p);
    let i = f.inspect(&r.request.reference);
    assert_eq!(
        i.baseline.as_ref().unwrap().availability,
        LearningAvailability::Intact
    );
    assert!(
        matches!(&i.baseline.unwrap().evidence,LearningEvidence::SkillVersion{reference,..}if reference==&baseline)
    );
    assert_eq!(
        f.service
            .skills()
            .list(&f.session, &f.skill_scope(), None, 0, 16)
            .unwrap()
            .total,
        1
    );
}
#[test]
fn learning_skill_requires_original_preview_and_exact_version() {
    let f = Fixture::new();
    let mut d = f.draft();
    let skill = f.skill(&package("1.0", b"new"));
    d.content = LearningContent::SkillCreate {
        reference: skill.view().reference,
        procedure: procedure(),
    };
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &d, None, &f.blobs)
        .is_err());
    let wrong = f.skill(&package("2.0", b"other"));
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &d, Some(&wrong), &f.blobs)
        .is_err());
}
#[test]
fn learning_missing_evidence_blob_does_not_relabel_intact_candidate() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let r = f.stage(&p);
    f.remove_blob(evidence::blob(&p.view.candidate.evidence[0]).unwrap());
    let i = f.inspect(&r.request.reference);
    assert_eq!(i.candidate_bytes, LearningAvailability::Intact);
    assert!(i.candidate.is_some());
    assert_eq!(
        i.evidence[0].availability,
        LearningAvailability::Unavailable
    );
}
#[test]
fn learning_missing_candidate_blob_does_not_claim_intact_metadata() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let r = f.stage(&p);
    f.remove_blob(&r.metadata);
    let i = f.inspect(&r.request.reference);
    assert_eq!(i.candidate_bytes, LearningAvailability::Unavailable);
    assert!(i.candidate.is_none());
    assert!(i.evidence.is_empty());
    assert_eq!(i.receipt.request, r.request);
}
#[test]
fn learning_missing_skill_blob_keeps_intact_candidate_metadata() {
    let f = Fixture::new();
    let mut d = f.draft();
    let skill = f.skill(&package("1.0", b"new"));
    d.content = LearningContent::SkillCreate {
        reference: skill.view().reference,
        procedure: procedure(),
    };
    let p = f
        .service
        .learning()
        .prepare_user(&f.session, &d, Some(&skill), &f.blobs)
        .unwrap();
    let r = f.stage(&p);
    f.remove_blob(r.proposed_bundle.as_ref().unwrap());
    let i = f.inspect(&r.request.reference);
    assert_eq!(i.candidate_bytes, LearningAvailability::Intact);
    assert_eq!(
        i.proposed_bundle_bytes,
        Some(LearningAvailability::Unavailable)
    );
}
#[test]
fn learning_source_head_tamper_blocks_fresh_stage_and_marks_history_unavailable() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let r = f.stage(&p);
    let key = format!("project.history.v1.{}", f.project);
    let old = f.service.store.load_projection(&key).unwrap().unwrap();
    f.service
        .store
        .commit(
            &key,
            old.revision,
            &Uuid::new_v4().to_string(),
            &old.value,
            &[],
        )
        .unwrap();
    let i = f.inspect(&r.request.reference);
    assert_eq!(i.candidate_bytes, LearningAvailability::Intact);
    assert_eq!(
        i.evidence[0].availability,
        LearningAvailability::Unavailable
    );
    let request = StageLearningRequest {
        command_id: Uuid::new_v4(),
        ..r.request
    };
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &request, Some(&p), &f.blobs)
        .is_err());
}
#[test]
fn learning_source_change_after_put_cannot_publish_a_receipt() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let request = f.request(&p);
    CHANGE_HISTORY.set(true);
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &request, Some(&p), &f.blobs)
        .is_err());
    assert!(f
        .service
        .learning()
        .receipt(&f.session, &request)
        .unwrap()
        .is_none());
}
#[test]
fn learning_removed_or_rolled_back_head_is_not_empty_history() {
    let f = Fixture::new();
    let d = f.draft();
    let r = f.stage(&f.prepare(&d));
    let old = f
        .service
        .store
        .load_projection(&ledger::key(f.project, d.proposal_id))
        .unwrap();
    let newer = f.stage(&f.prepare(&next(&d, &r)));
    OLD.with_borrow_mut(|o| *o = Some(None));
    assert!(f
        .service
        .learning()
        .receipt(&f.session, &newer.request)
        .is_err());
    OLD.with_borrow_mut(|o| *o = Some(old));
    assert!(f
        .service
        .learning()
        .receipt(&f.session, &r.request)
        .is_err());
}
#[test]
fn learning_failed_commit_has_no_ownership_or_receipt_and_can_retry_original() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let request = f.request(&p);
    let before = serde_json::to_value(
        f.service
            .store
            .project_deletion_inventory(&f.project.to_string())
            .unwrap(),
    )
    .unwrap();
    FAULT.set(Some("beforeCommit"));
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &request, Some(&p), &f.blobs)
        .is_err());
    assert_eq!(
        before,
        serde_json::to_value(
            f.service
                .store
                .project_deletion_inventory(&f.project.to_string())
                .unwrap()
        )
        .unwrap()
    );
    assert!(f
        .service
        .learning()
        .receipt(&f.session, &request)
        .unwrap()
        .is_none());
    assert!(
        !f.service
            .learning()
            .stage_user(&f.session, &request, Some(&p), &f.blobs)
            .unwrap()
            .duplicate
    );
}
#[test]
fn learning_pre_put_failure_does_not_store_candidate_bytes() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    FAULT.set(Some("beforePut"));
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &f.request(&p), Some(&p), &f.blobs)
        .is_err());
    assert!(f.blobs.get(&p.view.metadata).is_err());
}
#[test]
fn learning_inventory_keeps_all_versions_original_evidence_and_exact_sizes() {
    let f = Fixture::new();
    let d = f.draft();
    let p = f.prepare(&d);
    let a = f.stage(&p);
    let b = f.stage(&f.prepare(&next(&d, &a)));
    let inv = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    for blob in [
        &a.metadata,
        &b.metadata,
        evidence::blob(&p.view.candidate.evidence[0]).unwrap(),
    ] {
        let resource = inv
            .resources
            .iter()
            .find(|r| r.resource.identity == blob.hash)
            .unwrap();
        assert_eq!(resource.resource.bytes, Some(blob.size));
        assert_eq!(resource.referenced_by_projects, vec![f.project.to_string()]);
        assert!(!resource.physical_state_verified);
    }
    assert!(!inv.confirmation_available);
    assert_eq!(
        inv.records
            .iter()
            .filter(|r| r.id == a.source.event_sequence.to_string() || r.id == a.source.command_id)
            .count(),
        2
    );
}
#[test]
fn learning_paged_discovery_keeps_original_scope_and_does_not_truncate() {
    let f = Fixture::new();
    let evidence = f.evidence();
    for n in 0..18 {
        let mut d = LearningDraft {
            scope: f.scope(),
            proposal_id: Uuid::new_v4(),
            expected_version: 0,
            previous: None,
            title: format!("Proposal {n}"),
            rationale: "Review this exact evidence".into(),
            confidence_basis_points: 10,
            risk: LearningRisk::Low,
            content: LearningContent::MemoryAdd {
                text: "Proposed fact".into(),
            },
            evidence: vec![evidence.clone()],
        };
        d.risk = LearningRisk::High;
        f.stage(&f.prepare(&d));
    }
    let a = f
        .service
        .learning()
        .list(&f.session, f.project, None, 16)
        .unwrap();
    assert_eq!(a.items.len(), 16);
    let b = f
        .service
        .learning()
        .list(&f.session, f.project, a.next_cursor.as_deref(), 16)
        .unwrap();
    assert_eq!(b.items.len(), 2);
    assert!(b.next_cursor.is_none());
    let other = f.register("other");
    assert!(f
        .service
        .learning()
        .list(&f.session, other, a.next_cursor.as_deref(), 16)
        .is_err());
}
#[test]
fn learning_discovery_reports_unverifiable_heads_without_hiding_them() {
    let f = Fixture::new();
    let d = f.draft();
    f.stage(&f.prepare(&d));
    let key = ledger::key(f.project, d.proposal_id);
    let p = f.service.store.load_projection(&key).unwrap().unwrap();
    f.service
        .store
        .commit(&key, p.revision, &Uuid::new_v4().to_string(), &p.value, &[])
        .unwrap();
    let page = f
        .service
        .learning()
        .list(&f.session, f.project, None, 16)
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(
        page.items[0].issue,
        Some(LearningHistoryIssue::UnverifiableRecord)
    );
    assert!(page.items[0].receipt.is_none());
}
#[test]
fn learning_full_evidence_pin_and_proposal_digest_cannot_be_substituted() {
    let f = Fixture::new();
    let original = f.draft();
    let mut d = original.clone();
    if let LearningEvidenceRequest::ImportedHistorySection { pin } = &mut d.evidence[0] {
        pin.section_hash = "0".repeat(64);
    }
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &d, None, &f.blobs)
        .is_err());
    let p = f.prepare(&original);
    let r = f.stage(&p);
    let mut wrong = r.request.reference;
    wrong.candidate_digest = "0".repeat(64);
    assert!(f
        .service
        .learning()
        .inspect(&f.session, &wrong, &f.blobs)
        .is_err());
}
#[test]
fn learning_bounds_unknown_fields_and_known_secrets_reject_before_persistence() {
    let f = Fixture::new();
    let d = f.draft();
    let mut v = serde_json::to_value(&d).unwrap();
    v["author"] = "supervisor".into();
    assert!(serde_json::from_value::<LearningDraft>(v).is_err());
    for text in [
        "x".repeat(16 * 1024 + 1),
        "api_key=abcdefghijklmnopqrstuvwxyz123456".into(),
    ] {
        let mut d = d.clone();
        d.content = LearningContent::MemoryAdd { text };
        assert!(f
            .service
            .learning()
            .prepare_user(&f.session, &d, None, &f.blobs)
            .is_err());
    }
    let mut d = d;
    d.evidence = vec![d.evidence[0].clone(); 17];
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &d, None, &f.blobs)
        .is_err());
    assert!(f
        .service
        .learning()
        .list(&f.session, f.project, None, 16)
        .unwrap()
        .items
        .is_empty());
}
#[test]
fn learning_data_operations_leave_execution_and_active_context_unchanged() {
    let f = Fixture::new();
    let d = f.draft();
    let core = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let scope = f.skill_scope();
    let skills = f
        .service
        .skills()
        .list(&f.session, &scope, None, 0, 16)
        .unwrap();
    let p = f.prepare(&d);
    let r = f.stage(&p);
    f.inspect(&r.request.reference);
    f.service
        .learning()
        .list(&f.session, f.project, None, 16)
        .unwrap();
    assert_eq!(
        serde_json::to_value(core).unwrap(),
        serde_json::to_value(
            ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap()
    );
    assert_eq!(
        f.service
            .skills()
            .list(&f.session, &scope, None, 0, 16)
            .unwrap(),
        skills
    );
    let history = f
        .service
        .get_project_history(
            &f.session,
            &HistoryListRequest {
                expected_project_id: f.project,
                expected_project_revision: f.scope().expected_project_revision,
                expected_history_revision: None,
                after: 0,
                limit: 16,
            },
        )
        .unwrap();
    assert!(history.selection.is_empty());
    assert!(!p.view.inference_available);
}

#[test]
fn learning_full_sixteen_mib_skill_payload_remains_supported() {
    let f = Fixture::new();
    let mut d = f.draft();
    let mut b = package("full-domain", &vec![0xab; 8 * 1024 * 1024]);
    let instruction_bytes = STANDARD.decode(&b.files[0].data_base64).unwrap().len();
    b.files.push(SkillBundleFile {
        path: "assets/second.bin".into(),
        class: SkillFileClass::Asset,
        mode: 0o751,
        data_base64: STANDARD.encode(vec![0xcd; 8 * 1024 * 1024 - instruction_bytes]),
    });
    let skill = f.skill(&b);
    assert_eq!(skill.view().raw_bytes, 16 * 1024 * 1024);
    d.content = LearningContent::SkillCreate {
        reference: skill.view().reference.clone(),
        procedure: procedure(),
    };
    let p = f
        .service
        .learning()
        .prepare_user(&f.session, &d, Some(&skill), &f.blobs)
        .unwrap();
    let r = f.stage(&p);
    assert_eq!(
        f.inspect(&r.request.reference).proposed_bundle_bytes,
        Some(LearningAvailability::Intact)
    );
    let saved: PortableSkillBundle =
        serde_json::from_slice(&f.blobs.get(r.proposed_bundle.as_ref().unwrap()).unwrap()).unwrap();
    assert_eq!(saved, b);
}
#[test]
fn learning_exact_imported_skill_evidence_is_available_without_context_enablement() {
    let f = Fixture::new();
    let reference = f.import_skill(&package("baseline", b"old"));
    let mut d = f.draft();
    d.evidence = vec![LearningEvidenceRequest::SkillVersion { reference }];
    let r = f.stage(&f.prepare(&d));
    let i = f.inspect(&r.request.reference);
    assert_eq!(i.evidence.len(), 1);
    assert_eq!(i.evidence[0].availability, LearningAvailability::Intact);
    assert!(f
        .service
        .skills()
        .list(&f.session, &f.skill_scope(), None, 0, 16)
        .unwrap()
        .approvals
        .is_empty());
}
#[test]
fn learning_missing_original_evidence_prevents_preparation() {
    let f = Fixture::new();
    let d = f.draft();
    let source = {
        let _g = f.service.store.dispatch_guard().unwrap();
        evidence::resolve(
            &f.service,
            &_g,
            &f.session,
            &f.blobs,
            f.project,
            &d.evidence[0],
        )
        .unwrap()
    };
    f.remove_blob(evidence::blob(&source.view()).unwrap());
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &d, None, &f.blobs)
        .is_err());
}
#[test]
fn learning_corrupted_candidate_ciphertext_is_not_intact_data() {
    let f = Fixture::new();
    let r = f.stage(&f.prepare(&f.draft()));
    let path = f
        .dir
        .path()
        .join("blobs")
        .join(format!("{}.blob", r.metadata.hash));
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(path, bytes).unwrap();
    let i = f.inspect(&r.request.reference);
    assert_eq!(i.candidate_bytes, LearningAvailability::Unavailable);
    assert!(i.candidate.is_none());
    assert_eq!(i.receipt.source, r.source);
}
#[test]
fn learning_newer_staged_version_does_not_change_original_command_ack() {
    let f = Fixture::new();
    let d = f.draft();
    let first = f.stage(&f.prepare(&d));
    let second = f.stage(&f.prepare(&next(&d, &first)));
    let ack = f
        .service
        .learning()
        .stage_user(&f.session, &first.request, None, &f.blobs)
        .unwrap();
    assert_eq!(ack.source, first.source);
    assert_eq!(ack.request, first.request);
    assert_ne!(ack.request.reference, second.request.reference);
}
#[test]
fn learning_changed_preview_and_declared_author_fields_cannot_create_saved_data() {
    let f = Fixture::new();
    let p = f.prepare(&f.draft());
    let mut r = f.request(&p);
    r.preview_id = Uuid::new_v4();
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &r, Some(&p), &f.blobs)
        .is_err());
    let mut value = serde_json::to_value(f.draft_for(&p)).unwrap();
    value["content"]["kind"] = "permissionPolicy".into();
    assert!(serde_json::from_value::<LearningDraft>(value).is_err());
    let mut c = serde_json::to_value(&p.view.candidate).unwrap();
    c["author"]["kind"] = "supervisor".into();
    assert!(serde_json::from_value::<LearningCandidate>(c).is_err());
    assert!(f
        .service
        .learning()
        .list(&f.session, f.project, None, 16)
        .unwrap()
        .items
        .is_empty());
}

struct StageBarrier {
    wait: std::sync::Barrier,
    arrivals: std::sync::atomic::AtomicUsize,
}

#[test]
fn learning_two_connections_publish_one_original_candidate_after_both_stage_blobs() {
    let f = Fixture::new();
    let prepared = f.prepare(&f.draft());
    let request = f.request(&prepared);
    // This second Store is an independent connection to the same encrypted DB.
    // Both callers retain the same original core session and opaque preparation.
    let second =
        CoordinatorService::new(Store::open(f.dir.path().join("learning.db"), &[91; 32]).unwrap());
    let second_blobs = BlobStore::open(f.dir.path().join("blobs"), &[91; 32]).unwrap();
    let barrier = std::sync::Arc::new(StageBarrier {
        wait: std::sync::Barrier::new(2),
        arrivals: std::sync::atomic::AtomicUsize::new(0),
    });
    let run = |service: &CoordinatorService, blobs: &BlobStore| {
        AFTER_PUT_BARRIER.with_borrow_mut(|slot| *slot = Some(barrier.clone()));
        let receipt = service
            .learning()
            .stage_user(&f.session, &request, Some(&prepared), blobs)
            .unwrap();
        let inventory = serde_json::to_value(
            service
                .store
                .project_deletion_inventory(&f.project.to_string())
                .unwrap(),
        )
        .unwrap();
        (receipt, inventory)
    };
    let (a, b) = std::thread::scope(|scope| {
        let first = scope.spawn(|| run(&f.service, &f.blobs));
        let second = scope.spawn(|| run(&second, &second_blobs));
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_eq!(
        barrier.arrivals.load(std::sync::atomic::Ordering::SeqCst),
        2
    );
    assert_ne!(a.0.duplicate, b.0.duplicate);
    let mut original = a.0;
    let mut recovered = b.0;
    original.duplicate = true;
    recovered.duplicate = true;
    assert_eq!(original, recovered);
    assert_eq!(original.request, request);
    assert_eq!(original.source.revision, 1);
    assert_eq!(a.1, b.1);
    assert_eq!(
        f.service
            .store
            .replay(
                &ledger::key(f.project, request.reference.proposal_id),
                0,
                16
            )
            .unwrap()
            .len(),
        1
    );
    let versions = f
        .service
        .learning()
        .history(
            &f.session,
            f.project,
            request.reference.proposal_id,
            None,
            16,
        )
        .unwrap();
    assert_eq!(versions.items, vec![original.clone()]);
    assert!(versions.next_before.is_none());
    let again = second
        .learning()
        .stage_user(&f.session, &request, None, &second_blobs)
        .unwrap();
    assert_eq!(again, original);
    assert_eq!(
        b.1,
        serde_json::to_value(
            second
                .store
                .project_deletion_inventory(&f.project.to_string())
                .unwrap()
        )
        .unwrap()
    );
}

#[path = "learning_export_tests.rs"]
mod export_tests;

#[path = "learning_lifecycle_tests.rs"]
mod lifecycle;

#[path = "learning_native_evidence_tests.rs"]
mod native_evidence;
