use super::*;
#[cfg(test)]
use crate::projects::ProjectSelectionFixture as _;
use codeswitch_orchestrator::{
    project_history::*,
    service::projects::{OpenProjectRequest, ProjectOpenOperation},
};
use codeswitch_storage::{BlobRef, Store};
use fs2::FileExt;
use std::{io::Write, sync::mpsc, time::Duration};
struct Fixture {
    dir: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    project: Uuid,
    pin: HistoryPin,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(dir.path().join("learning.db"), &[89; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let blobs = Arc::new(BlobStore::open(dir.path().join("blobs"), &[89; 32]).unwrap());
        let mut f = Self {
            dir,
            service,
            session,
            blobs,
            project: Uuid::nil(),
            pin: HistoryPin {
                conversation_id: Uuid::nil(),
                raw_hash: String::new(),
                section_index: 0,
                section_hash: String::new(),
            },
        };
        f.project = f.register("original");
        let scope = f.scope();
        let p=f.service.preview_project_history(&f.session,&HistoryPreviewRequest{expected_project_id:f.project,expected_project_revision:scope.expected_project_revision,format:HistoryInputFormat::Text,file_name:"evidence.txt".into(),content:"User imported observation: record the build prerequisite for later evaluation. No model or check ran.".into()}).unwrap();
        let v = p.view();
        f.service
            .import_project_history(
                &f.session,
                &HistoryImportRequest {
                    command_id: Uuid::new_v4(),
                    expected_project_id: f.project,
                    expected_project_revision: scope.expected_project_revision,
                    expected_history_revision: 0,
                    preview_id: v.preview_id,
                    preview_digest: v.preview_digest,
                    document_ids: vec![v.documents[0].document_id],
                },
                Some(&p),
                &f.blobs,
            )
            .unwrap();
        f.pin = f
            .service
            .read_project_history(
                &f.session,
                &HistoryReadRequest {
                    expected_project_id: f.project,
                    expected_project_revision: scope.expected_project_revision,
                    conversation_id: v.documents[0].document_id,
                    raw_hash: v.documents[0].raw_hash.clone(),
                    after: 0,
                    limit: 16,
                },
                &f.blobs,
            )
            .unwrap()
            .sections[0]
            .pin
            .clone();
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
    fn held(&self) -> Held {
        Held {
            service: Arc::clone(&self.service),
            session: Arc::clone(&self.session),
            blobs: Arc::clone(&self.blobs),
            _app_lock: File::create(self.dir.path().join("app.lock"))
                .unwrap()
                .into(),
        }
    }
    fn stamp(&self) -> (Uuid, u64) {
        (self.session.instance(), self.session.generation())
    }
    fn draft(&self) -> LearningDraft {
        LearningDraft {
            scope: self.scope(),
            proposal_id: Uuid::new_v4(),
            expected_version: 0,
            previous: None,
            title: "Build prerequisite".into(),
            rationale: "Preserve the original imported observation for later evaluation.".into(),
            confidence_basis_points: 6300,
            risk: LearningRisk::Medium,
            content: LearningContent::MemoryAdd {
                text: "Confirm the generated manifest before a future build.".into(),
            },
            evidence: vec![LearningEvidenceRequest::ImportedHistorySection {
                pin: self.pin.clone(),
            }],
        }
    }
    fn prepare(
        &self,
        b: &Arc<LearningBroker>,
        d: &LearningDraft,
        skill: Option<&PreparedSkillImport>,
    ) -> LearningPreview {
        let p = self
            .service
            .learning()
            .prepare_user(&self.session, d, skill, &self.blobs)
            .unwrap();
        let v = p.view();
        LearningBroker::replace_prepared(
            &mut b.entries.lock().unwrap(),
            Some(Prepared {
                scope: d.scope.clone(),
                proposal: Arc::new(p),
            }),
        )
        .unwrap();
        v
    }
    fn prepare_read(
        &self,
        b: &Arc<LearningBroker>,
        d: &LearningDraft,
    ) -> (LearningPrepareRequest, LearningReadView) {
        let identity = self.identity(b, LearningReadKind::Prepare, &(d, None::<Uuid>));
        let request = LearningPrepareRequest {
            identity: identity.clone(),
            draft: d.clone(),
            bundle_preview_id: None,
        };
        let ReadStart::Work(mut work) = b.begin_read(&identity).unwrap() else {
            panic!("original prepare read")
        };
        work.held = Some(self.held());
        work.enter().unwrap();
        let preview = self.prepare(b, d, None);
        let view = work
            .read(Ok(LearningReadResult::Prepare(Box::new(preview))))
            .unwrap();
        (request, view)
    }
    fn request(&self, d: &LearningDraft, v: &LearningPreview) -> StageLearningRequest {
        StageLearningRequest {
            command_id: Uuid::new_v4(),
            scope: d.scope.clone(),
            preview_id: v.preview_id,
            reference: v.reference.clone(),
            expected_version: d.expected_version,
        }
    }
    fn work(&self, b: &Arc<LearningBroker>, r: &StageLearningRequest) -> Work {
        let StageStart::Work(mut w) = b.begin_stage(r).unwrap() else {
            panic!("new original worker")
        };
        w.held = Some(self.held());
        w
    }
    fn commit(&self, b: &Arc<LearningBroker>, r: &StageLearningRequest) -> LearningStageView {
        let w = self.work(b, r);
        w.enter().unwrap();
        let p = Arc::clone(
            &b.entries
                .lock()
                .unwrap()
                .prepared
                .as_ref()
                .unwrap()
                .proposal,
        );
        let receipt = self
            .service
            .learning()
            .stage_user(&self.session, r, Some(&p), &self.blobs)
            .unwrap();
        w.stage(Ok(receipt)).unwrap()
    }
    fn identity(
        &self,
        b: &Arc<LearningBroker>,
        kind: LearningReadKind,
        payload: &impl Serialize,
    ) -> LearningReadIdentity {
        LearningReadIdentity {
            token: b.reserve(Uuid::new_v4(), self.stamp()).unwrap(),
            kind,
            request_digest: digest(payload).unwrap(),
        }
    }
    fn data(&self, b: &Arc<LearningBroker>, q: &LearningDataQuery) -> LearningReadView {
        let r = self.identity(b, LearningReadKind::Data, q);
        let ReadStart::Work(mut w) = b.begin_read(&r).unwrap() else {
            panic!("read")
        };
        w.held = Some(self.held());
        w.enter().unwrap();
        let out = perform_data(w.held.as_ref().unwrap(), q);
        w.read(out).unwrap()
    }
    fn remove(&self, b: &BlobRef) {
        std::fs::remove_file(
            self.dir
                .path()
                .join("blobs")
                .join(format!("{}.blob", b.hash)),
        )
        .unwrap();
    }
    fn skill(&self, version: &str) -> PreparedSkillImport {
        self.service
            .skills()
            .preview_import(&self.session, &self.skill_scope(), &portable(version))
            .unwrap()
    }
    fn import_skill(&self, p: &PreparedSkillImport) -> SkillVersionRef {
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
                Some(p),
                &self.blobs,
            )
            .unwrap();
        v.reference
    }
}
fn portable(version: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"format":"codeswitchos.skill.v1","sidecar":{"namespace":"learning-fixture","name":"build","version":version,"origin":"User-submitted local fixture","license":"MIT","entrypoints":["SKILL.md"],"dependencies":[],"declaredPermissions":[],"nativeOnly":null,"overlayBase":null},"files":[{"path":"SKILL.md","class":"instruction","mode":420,"dataBase64":"UmV2aWV3IHRoZSBidWlsZCBwcmVyZXF1aXNpdGUu"}]})).unwrap()
}
fn procedure() -> LearningProcedure {
    LearningProcedure {
        applicability: "Only after the original build context is reviewed.".into(),
        preconditions: vec!["Read the documented prerequisite.".into()],
        inputs: vec!["The original project evidence.".into()],
        outputs: vec!["An evaluation proposal.".into()],
        steps: vec!["Compare the manifest requirement.".into()],
        verification: vec!["Run approved isolated evaluation later.".into()],
        failure_handling: vec!["Keep the proposal inactive.".into()],
        rollback: vec!["Retain the previous approved version.".into()],
    }
}
#[test]
fn learning_desktop_entered_failure_requires_actual_absence_before_exact_retry() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    let w = f.work(&b, &r);
    w.enter().unwrap();
    let failed = w.stage(Err("injected precommit failure".into())).unwrap();
    assert!(
        failed.worker_entered
            && !failed.retry_available
            && !failed.verified_absent
            && failed.preview_retained
    );
    assert!(b.begin_stage(&r).is_err());
    let sample = b.lookup_sample(&r).unwrap();
    let absent = f.service.learning().receipt(&f.session, &r).unwrap();
    assert!(absent.is_none());
    let out = b.reconcile(&r, &sample, absent).unwrap();
    assert!(out.operation.unwrap().retry_available);
    let saved = f.commit(&b, &r);
    assert_eq!(saved.phase, LearningStagePhase::Saved);
}
#[test]
fn learning_desktop_lost_ack_recovers_original_receipt_without_reentering() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    let w = f.work(&b, &r);
    w.enter().unwrap();
    let p = Arc::clone(
        &b.entries
            .lock()
            .unwrap()
            .prepared
            .as_ref()
            .unwrap()
            .proposal,
    );
    let receipt = f
        .service
        .learning()
        .stage_user(&f.session, &r, Some(&p), &f.blobs)
        .unwrap();
    let failed = w.stage(Err("injected lost commit ACK".into())).unwrap();
    assert!(!failed.retry_available);
    assert!(b.begin_stage(&r).is_err());
    let sample = b.lookup_sample(&r).unwrap();
    let ack = f.service.learning().receipt(&f.session, &r).unwrap();
    assert_eq!(ack.as_ref().unwrap().source, receipt.source);
    let saved = b.reconcile(&r, &sample, ack).unwrap().operation.unwrap();
    assert_eq!(saved.phase, LearningStagePhase::Saved);
    assert!(!saved.preview_retained && !saved.retry_available);
    assert!(matches!(b.begin_stage(&r).unwrap(), StageStart::Cached(_)));
    let before = b.lookup_sample(&r).unwrap();
    assert!(b.reconcile(&r, &before, None).is_err());
    assert_eq!(b.operation(&r).unwrap().unwrap(), saved);
}
#[test]
fn learning_desktop_panic_keeps_entered_attempt_unconfirmed_until_lookup() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    let w = f.work(&b, &r);
    w.enter().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _w = w;
        panic!("injected original-worker panic");
    }));
    assert!(result.is_err());
    let v = b.operation(&r).unwrap().unwrap();
    assert!(!v.in_flight && v.worker_entered && !v.retry_available && !v.verified_absent);
    assert!(b.begin_stage(&r).is_err());
    let sample = b.lookup_sample(&r).unwrap();
    assert!(
        b.reconcile(&r, &sample, None)
            .unwrap()
            .operation
            .unwrap()
            .retry_available
    );
}
#[test]
fn learning_desktop_shutdown_before_entry_has_no_core_commit() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    let w = f.work(&b, &r);
    b.shutdown();
    assert!(w.enter().is_err());
    let stopped = w.stage(Err("not entered".into())).unwrap();
    assert_eq!(stopped.phase, LearningStagePhase::NotEntered);
    assert!(!stopped.worker_entered && stopped.verified_absent);
    assert!(f
        .service
        .learning()
        .receipt(&f.session, &r)
        .unwrap()
        .is_none());
    assert!(b.begin_stage(&r).is_err());
}
#[test]
fn learning_desktop_shutdown_after_entry_allows_original_atomic_completion() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    let w = f.work(&b, &r);
    w.enter().unwrap();
    b.shutdown();
    let p = Arc::clone(
        &b.entries
            .lock()
            .unwrap()
            .prepared
            .as_ref()
            .unwrap()
            .proposal,
    );
    let ack = f
        .service
        .learning()
        .stage_user(&f.session, &r, Some(&p), &f.blobs)
        .unwrap();
    let saved = w.stage(Ok(ack)).unwrap();
    assert_eq!(saved.phase, LearningStagePhase::Saved);
    assert!(saved.worker_entered && !saved.in_flight);
}
#[test]
fn learning_desktop_lookup_sampled_none_cannot_settle_new_same_command() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    let sample = b.lookup_sample(&r).unwrap();
    assert!(sample.operation.is_none());
    let w = f.work(&b, &r);
    w.enter().unwrap();
    w.stage(Err("new attempt ended".into())).unwrap();
    assert!(b.reconcile(&r, &sample, None).is_err());
    assert!(!b.operation(&r).unwrap().unwrap().verified_absent);
}
#[test]
fn learning_desktop_lookup_epoch_rejects_same_view_aba_replacement() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    drop(f.work(&b, &r));
    let sample = b.lookup_sample(&r).unwrap();
    let before = sample.operation.clone();
    {
        let mut e = b.entries.lock().unwrap();
        e.stage_epoch += 1;
        e.stage = before.clone();
    }
    assert_eq!(b.operation(&r).unwrap(), before);
    assert!(b.reconcile(&r, &sample, None).is_err());
    assert_eq!(b.operation(&r).unwrap(), before);
}
#[test]
fn learning_desktop_barrier_old_lookup_rejects_completed_retry() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    drop(f.work(&b, &r));
    let (sampled, seen) = mpsc::sync_channel(1);
    let (resume, wait) = mpsc::sync_channel(1);
    std::thread::scope(|scope| {
        let other = Arc::clone(&b);
        let original = r.clone();
        let fixture = &f;
        let reader = scope.spawn(move || {
            let sample = other.lookup_sample(&original).unwrap();
            let absence = fixture
                .service
                .learning()
                .receipt(&fixture.session, &original)
                .unwrap();
            sampled.send(()).unwrap();
            wait.recv().unwrap();
            other.reconcile(&original, &sample, absence)
        });
        seen.recv_timeout(Duration::from_secs(5)).unwrap();
        let work = f.work(&b, &r);
        work.enter().unwrap();
        work.stage(Err("retry ended without ACK".into())).unwrap();
        resume.send(()).unwrap();
        assert!(reader.join().unwrap().is_err());
    });
    assert!(!b.operation(&r).unwrap().unwrap().verified_absent);
}
#[test]
fn learning_desktop_replacing_resolved_preview_updates_old_retry_facts() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    let work = f.work(&b, &r);
    work.enter().unwrap();
    work.stage(Err("entered failure".into())).unwrap();
    let sample = b.lookup_sample(&r).unwrap();
    let absence = f.service.learning().receipt(&f.session, &r).unwrap();
    assert!(absence.is_none());
    b.reconcile(&r, &sample, absence).unwrap();
    let before = b.operation(&r).unwrap().unwrap();
    assert!(before.preview_retained && before.retry_available);
    let mut next = d.clone();
    next.proposal_id = Uuid::new_v4();
    f.prepare(&b, &next, None);
    let after = b.operation(&r).unwrap().unwrap();
    assert!(after.revision > before.revision && !after.preview_retained && !after.retry_available);
    assert!(b.begin_stage(&r).is_err());
}
#[test]
fn learning_desktop_navigation_keeps_original_preparation_and_ack() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    let saved = f.commit(&b, &r);
    f.register("other");
    let ack = f
        .service
        .learning()
        .receipt(&f.session, &r)
        .unwrap()
        .unwrap();
    assert_eq!(ack.source, saved.receipt.unwrap().source);
    let read = perform_data(&f.held(), &LearningDataQuery::Inspect(r.reference.clone())).unwrap();
    assert!(matches!(read, LearningReadResult::Inspect(_)));
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &d, None, &f.blobs)
        .is_err());
}
#[test]
fn learning_desktop_unresolved_preparation_survives_navigation_and_new_preview_refusal() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    let w = f.work(&b, &r);
    w.enter().unwrap();
    w.stage(Err("unknown outcome".into())).unwrap();
    f.register("other");
    let identity = f.identity(
        &b,
        LearningReadKind::Bundle,
        &"synthetic reservation metadata",
    );
    assert!(b.begin_read(&identity).is_err());
    assert_eq!(
        b.entries
            .lock()
            .unwrap()
            .prepared
            .as_ref()
            .unwrap()
            .proposal
            .view(),
        v
    );
}
#[test]
fn learning_desktop_changed_original_command_fields_are_rejected() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    drop(f.work(&b, &r));
    for n in 0..3 {
        let mut changed = r.clone();
        match n {
            0 => changed.preview_id = Uuid::new_v4(),
            1 => changed.scope.expected_project_revision += 1,
            _ => changed.reference.candidate_digest = "f".repeat(64),
        }
        assert!(b.operation(&changed).is_err());
        assert!(b.begin_stage(&changed).is_err());
    }
}
#[test]
fn learning_desktop_saved_history_lookup_does_not_restore_preparation() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    f.commit(&b, &r);
    let fresh = LearningBroker::default();
    let sample = fresh.lookup_sample(&r).unwrap();
    let out = fresh
        .reconcile(
            &r,
            &sample,
            f.service.learning().receipt(&f.session, &r).unwrap(),
        )
        .unwrap();
    assert!(out.operation.is_none() && out.receipt.is_some());
    assert!(fresh.entries.lock().unwrap().prepared.is_none());
}
#[test]
fn learning_desktop_reservation_recovery_never_starts_read() {
    let f = Fixture::new();
    let b = LearningBroker::default();
    let id = Uuid::new_v4();
    let token = b.reserve(id, f.stamp()).unwrap();
    assert_eq!(b.reserve(id, f.stamp()).unwrap(), token);
    assert_eq!(
        b.reservation(&LearningReservationRequest { read_id: id }, f.stamp())
            .unwrap(),
        Some(token)
    );
    assert!(b.entries.lock().unwrap().read.is_none());
    assert!(b
        .reservation(
            &LearningReservationRequest {
                read_id: Uuid::new_v4()
            },
            f.stamp()
        )
        .unwrap()
        .is_none());
}
#[test]
fn learning_desktop_old_ticket_never_resamples_after_bounded_eviction() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let first = f.identity(&b, LearningReadKind::Data, &"first");
    let ReadStart::Work(w) = b.begin_read(&first).unwrap() else {
        panic!()
    };
    w.read(Err("synthetic read error".into())).unwrap();
    for _ in 0..40 {
        let next = f.identity(&b, LearningReadKind::Data, &"next");
        let ReadStart::Work(w) = b.begin_read(&next).unwrap() else {
            panic!()
        };
        w.read(Err("synthetic read error".into())).unwrap();
    }
    assert_eq!(b.entries.lock().unwrap().retired.len(), TOMBSTONES);
    assert!(b.read_status(&first).unwrap().is_none());
    assert!(b.begin_read(&first).is_err());
    let new = b.reserve(first.token.read_id, f.stamp()).unwrap();
    assert_ne!(new, first.token);
    assert!(new.ticket > first.token.ticket);
}
#[test]
fn learning_desktop_retired_status_binds_exact_completed_identity() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let r = f.identity(&b, LearningReadKind::Data, &"original");
    let ReadStart::Work(w) = b.begin_read(&r).unwrap() else {
        panic!()
    };
    assert!(b.reserve(Uuid::new_v4(), f.stamp()).is_err());
    w.read(Err("read error".into())).unwrap();
    b.reserve(Uuid::new_v4(), f.stamp()).unwrap();
    let v = b.read_status(&r).unwrap().unwrap();
    assert_eq!(v.phase, LearningReadPhase::Retired);
    assert_eq!(v.revision, 3);
    assert!(!v.in_flight && v.result.is_none());
    assert!(matches!(b.begin_read(&r).unwrap(), ReadStart::Cached(_)));
    let mut changed = r.clone();
    changed.request_digest = "f".repeat(64);
    assert!(b.read_status(&changed).is_err());
    assert!(b.begin_read(&changed).is_err());
}
#[test]
fn learning_desktop_tickets_bind_broker_core_and_refuse_exhaustion() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let r = f.identity(&b, LearningReadKind::Data, &"read");
    assert!(Arc::new(LearningBroker::default()).begin_read(&r).is_err());
    let mut changed = r.clone();
    changed.token.core_generation += 1;
    assert!(b.begin_read(&changed).is_err());
    b.entries.lock().unwrap().ticket = MAX_SAFE;
    assert!(b.reserve(Uuid::new_v4(), f.stamp()).is_err());
    assert_eq!(b.entries.lock().unwrap().ticket, MAX_SAFE);
}
#[test]
fn learning_desktop_required_null_and_unknown_fields_are_strict() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let identity = f.identity(&b, LearningReadKind::Prepare, &(&d, None::<Uuid>));
    let r = LearningPrepareRequest {
        identity,
        draft: d,
        bundle_preview_id: None,
    };
    let mut v = serde_json::to_value(&r).unwrap();
    assert!(serde_json::from_value::<LearningPrepareRequest>(v.clone()).is_ok());
    v.as_object_mut().unwrap().remove("bundlePreviewId");
    assert!(serde_json::from_value::<LearningPrepareRequest>(v).is_err());
    let mut v = serde_json::to_value(r).unwrap();
    v["author"] = serde_json::json!("supervisor");
    assert!(serde_json::from_value::<LearningPrepareRequest>(v).is_err());
    for name in ["cursor", "before"] {
        let mut v = if name == "cursor" {
            serde_json::json!({"projectId":f.project,"cursor":null,"limit":16})
        } else {
            serde_json::json!({"projectId":f.project,"proposalId":Uuid::new_v4(),"before":null,"limit":16})
        };
        v.as_object_mut().unwrap().remove(name);
        if name == "cursor" {
            assert!(serde_json::from_value::<LearningListRequest>(v).is_err());
        } else {
            assert!(serde_json::from_value::<LearningHistoryRequest>(v).is_err());
        }
    }
}
#[test]
fn learning_desktop_counted_output_covers_real_maximum_bundle_and_worst_structural_page() {
    let f = Fixture::new();
    let mut portable: serde_json::Value = serde_json::from_slice(&portable("maximum")).unwrap();
    let original = portable["files"][0].clone();
    let mut files = vec![original.clone()];
    for i in 1..1024 {
        let mut file = original.clone();
        file["path"] = serde_json::json!(format!("{i:04}/{}", "\"".repeat(500)));
        file["class"] = serde_json::json!("asset");
        files.push(file);
    }
    portable["files"] = serde_json::json!(files);
    let p = f
        .service
        .skills()
        .preview_import(
            &f.session,
            &f.skill_scope(),
            &serde_json::to_vec(&portable).unwrap(),
        )
        .unwrap();
    let view = p.view();
    assert_eq!(view.files.len(), 1024);
    checked_bound(&view, OUTPUT_BYTES - 8192).unwrap();
    let q = LearningDataQuery::SourceSections(HistoryReadRequest {
        expected_project_id: f.project,
        expected_project_revision: f.scope().expected_project_revision,
        conversation_id: f.pin.conversation_id,
        raw_hash: f.pin.raw_hash.clone(),
        after: 0,
        limit: 16,
    });
    let LearningReadResult::SourceSections(mut page) = perform_data(&f.held(), &q).unwrap() else {
        panic!()
    };
    let section = page.sections[0].clone();
    page.sections = (0..16)
        .map(|_| {
            let mut s = section.clone();
            s.text = "\u{0001}".repeat(16384);
            s
        })
        .collect();
    checked_bound(&page, OUTPUT_BYTES - 8192).unwrap();
    assert!(checked_bound(&serde_json::json!({"revision":MAX_SAFE+1}), OUTPUT_BYTES).is_err());
    assert!(checked_bound(&"x".repeat(OUTPUT_BYTES), OUTPUT_BYTES).is_err());
}
#[test]
fn learning_desktop_original_blocking_worker_retains_lock_after_abandoned_await() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let v = f.prepare(&b, &d, None);
    let r = f.request(&d, &v);
    let mut w = f.work(&b, &r);
    let original = File::create(f.dir.path().join("held.lock")).unwrap();
    original.try_lock_exclusive().unwrap();
    w.held.as_mut().unwrap()._app_lock = original.try_clone().unwrap().into();
    drop(original);
    let probe = File::open(f.dir.path().join("held.lock")).unwrap();
    let (start, started) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let (end, ended) = mpsc::sync_channel(1);
    let handle = tauri::async_runtime::spawn_blocking(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            w.enter().unwrap();
            start.send(()).unwrap();
            wait.recv().unwrap();
            let _work = w;
            panic!("original worker panic");
        }));
        assert!(result.is_err());
        end.send(()).unwrap();
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(handle);
    assert!(probe.try_lock_exclusive().is_err());
    assert!(Permit::acquire(&b.busy).is_err());
    assert!(Permit::acquire(&b.lookup_busy).is_ok());
    b.shutdown();
    release.send(()).unwrap();
    ended.recv_timeout(Duration::from_secs(5)).unwrap();
    probe.try_lock_exclusive().unwrap();
    assert!(!b.busy.load(Ordering::Acquire));
    assert!(!b.operation(&r).unwrap().unwrap().retry_available);
}
#[test]
fn learning_desktop_actual_encrypted_journey_exports_original_wire() {
    let f = Fixture::new();
    let b = Arc::new(LearningBroker::default());
    let d = f.draft();
    let (prepare_request, prepare_view) = f.prepare_read(&b, &d);
    let Some(LearningReadResult::Prepare(preview)) = prepare_view.result.clone() else {
        panic!("actual prepare")
    };
    let preview = *preview;
    let request = f.request(&d, &preview);
    let saved = f.commit(&b, &request);
    assert!(saved.receipt.is_some());
    let receipt = saved.receipt.clone().unwrap();
    let lookup = b
        .reconcile(
            &request,
            &b.lookup_sample(&request).unwrap(),
            f.service.learning().receipt(&f.session, &request).unwrap(),
        )
        .unwrap();
    let list_query = LearningDataQuery::List(LearningListRequest {
        project_id: f.project,
        cursor: None,
        limit: 16,
    });
    let list = f.data(&b, &list_query);
    let history_query = LearningDataQuery::History(LearningHistoryRequest {
        project_id: f.project,
        proposal_id: d.proposal_id,
        before: None,
        limit: 16,
    });
    let history = f.data(&b, &history_query);
    let inspect_query = LearningDataQuery::Inspect(request.reference.clone());
    let inspection = f.data(&b, &inspect_query);
    let history_source_query = LearningDataQuery::SourcesHistory(HistoryListRequest {
        expected_project_id: f.project,
        expected_project_revision: d.scope.expected_project_revision,
        expected_history_revision: None,
        after: 0,
        limit: 16,
    });
    let history_sources = f.data(&b, &history_source_query);
    let section_query = LearningDataQuery::SourceSections(HistoryReadRequest {
        expected_project_id: f.project,
        expected_project_revision: d.scope.expected_project_revision,
        conversation_id: f.pin.conversation_id,
        raw_hash: f.pin.raw_hash.clone(),
        after: 0,
        limit: 16,
    });
    let sections = f.data(&b, &section_query);
    let baseline = f.skill("1");
    let baseline_ref = f.import_skill(&baseline);
    let proposed = f.skill("2");
    let bundle = proposed.view();
    let mut patch = f.draft();
    patch.title = "Complete build procedure patch".into();
    patch.content = LearningContent::SkillPatch {
        baseline: baseline_ref.clone(),
        reference: bundle.reference.clone(),
        procedure: procedure(),
    };
    patch.evidence.push(LearningEvidenceRequest::SkillVersion {
        reference: baseline_ref,
    });
    let patch_preview = f.prepare(&b, &patch, Some(&proposed));
    let patch_request = f.request(&patch, &patch_preview);
    let patch_saved = f.commit(&b, &patch_request);
    let skill_query = LearningDataQuery::SourcesSkills(LearningSkillsRequest {
        scope: f.skill_scope(),
        expected_registry_revision: None,
        after: 0,
        limit: 16,
    });
    let skills = f.data(&b, &skill_query);
    let create_bundle = f.skill("3");
    let mut create = f.draft();
    create.title = "Complete build procedure creation".into();
    create.content = LearningContent::SkillCreate {
        reference: create_bundle.view().reference,
        procedure: procedure(),
    };
    let create_preview = f.prepare(&b, &create, Some(&create_bundle));
    let create_request = f.request(&create, &create_preview);
    let create_saved = f.commit(&b, &create_request);
    let mut revision = d.clone();
    revision.expected_version = 1;
    revision.previous = Some(request.reference.clone());
    revision.title = "Revised build prerequisite".into();
    let revised_preview = f.prepare(&b, &revision, None);
    let revised_request = f.request(&revision, &revised_preview);
    let revised_saved = f.commit(&b, &revised_request);
    let older_query = LearningDataQuery::History(LearningHistoryRequest {
        project_id: f.project,
        proposal_id: d.proposal_id,
        before: Some(2),
        limit: 1,
    });
    let older = f.data(&b, &older_query);
    f.remove(&BlobRef {
        hash: f.pin.raw_hash.clone(),
        size: 1,
    });
    let missing_evidence = f.data(&b, &inspect_query);
    let Some(LearningReadResult::Inspect(i)) = &missing_evidence.result else {
        panic!()
    };
    assert!(i.candidate.is_some());
    assert_eq!(
        i.evidence[0].availability,
        LearningAvailability::Unavailable
    );
    let patch_receipt = patch_saved.receipt.as_ref().unwrap();
    f.remove(patch_receipt.proposed_bundle.as_ref().unwrap());
    let missing_bundle_query = LearningDataQuery::Inspect(patch_request.reference.clone());
    let missing_bundle = f.data(&b, &missing_bundle_query);
    f.remove(&receipt.metadata);
    let missing_candidate = f.data(&b, &inspect_query);
    let Some(LearningReadResult::Inspect(i)) = &missing_candidate.result else {
        panic!()
    };
    assert!(i.candidate.is_none() && i.evidence.is_empty());
    f.register("navigated");
    let historical = b
        .reconcile(
            &request,
            &b.lookup_sample(&request).unwrap(),
            f.service.learning().receipt(&f.session, &request).unwrap(),
        )
        .unwrap();
    assert!(historical.receipt.is_some());
    // Work::read intentionally turns a core error into a terminal Failed view.
    // Require every advertised producer case to contain its actual typed data.
    for view in [
        &prepare_view,
        &list,
        &history,
        &inspection,
        &history_sources,
        &sections,
        &skills,
        &older,
        &missing_evidence,
        &missing_bundle,
        &missing_candidate,
    ] {
        assert_eq!(view.phase, LearningReadPhase::Complete);
        assert!(!view.in_flight);
        assert_eq!(view.error_code, None);
        assert!(view.result.is_some());
    }
    let Some(LearningReadResult::List(page)) = &list.result else {
        panic!("actual list")
    };
    assert_eq!(page.project_id, f.project);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].proposal_id, Some(d.proposal_id));
    assert_eq!(page.items[0].receipt.as_ref().unwrap().request, request);
    assert_eq!(page.items[0].issue, None);
    assert_eq!(page.next_cursor, None);
    let Some(LearningReadResult::History(page)) = &history.result else {
        panic!("actual history")
    };
    assert_eq!(page.proposal_id, d.proposal_id);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].request, request);
    assert_eq!(page.next_before, None);
    let Some(LearningReadResult::Inspect(value)) = &inspection.result else {
        panic!("actual inspection")
    };
    assert_eq!(value.receipt.request, request);
    assert_eq!(value.candidate.as_ref(), Some(&preview.candidate));
    assert_eq!(value.candidate_bytes, LearningAvailability::Intact);
    assert_eq!(value.proposed_bundle_bytes, None);
    assert_eq!(value.evidence.len(), 1);
    assert_eq!(value.evidence[0].availability, LearningAvailability::Intact);
    let Some(LearningReadResult::SourcesHistory(page)) = &history_sources.result else {
        panic!("actual history sources")
    };
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].conversation_id, f.pin.conversation_id);
    assert_eq!(page.items[0].raw_hash, f.pin.raw_hash);
    let Some(LearningReadResult::SourceSections(page)) = &sections.result else {
        panic!("actual source sections")
    };
    assert_eq!(page.sections.len(), 1);
    assert_eq!(page.sections[0].pin, f.pin);
    let Some(LearningReadResult::SourcesSkills(page)) = &skills.result else {
        panic!("actual saved skill sources")
    };
    assert_eq!(page.items.len(), 1);
    let LearningContent::SkillPatch { baseline, .. } = &patch.content else {
        panic!("patch baseline")
    };
    assert_eq!(&page.items[0].reference, baseline);
    let Some(LearningReadResult::History(page)) = &older.result else {
        panic!("actual older version page")
    };
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].request, request);
    assert_eq!(page.next_before, None);
    let Some(LearningReadResult::Inspect(value)) = &missing_bundle.result else {
        panic!("actual missing bundle inspection")
    };
    assert_eq!(value.receipt.request, patch_request);
    assert_eq!(value.candidate.as_ref(), Some(&patch_preview.candidate));
    assert_eq!(value.candidate_bytes, LearningAvailability::Intact);
    assert_eq!(
        value.proposed_bundle_bytes,
        Some(LearningAvailability::Unavailable)
    );
    let Some(LearningReadResult::Inspect(value)) = &missing_candidate.result else {
        panic!("actual missing candidate inspection")
    };
    assert_eq!(value.receipt.request, request);
    assert_eq!(value.candidate_bytes, LearningAvailability::Unavailable);
    assert!(value.candidate.is_none() && value.evidence.is_empty());
    assert_eq!(historical.receipt.as_ref().unwrap().request, request);
    let raw = serde_json::json!({"schemaVersion":1,"provenance":{"kind":"actualEncryptedUserSubmission","temporaryCheckout":true,"providerCalls":false,"evaluationAvailable":false,"promotionAvailable":false},"draft":d,"prepareRequest":prepare_request,"prepareView":prepare_view,"preview":preview,"request":request,"saved":saved,"lookup":lookup,"listQuery":list_query,"list":list,"historyQuery":history_query,"history":history,"inspectQuery":inspect_query,"inspection":inspection,"historySourceQuery":history_source_query,"historySources":history_sources,"sectionQuery":section_query,"sections":sections,"bundle":bundle,"patchDraft":patch,"patchPreview":patch_preview,"patchRequest":patch_request,"patchSaved":patch_saved,"skillQuery":skill_query,"skills":skills,"createDraft":create,"createPreview":create_preview,"createRequest":create_request,"createSaved":create_saved,"revisionDraft":revision,"revisedPreview":revised_preview,"revisedSaved":revised_saved,"olderQuery":older_query,"older":older,"missingEvidence":missing_evidence,"missingBundleQuery":missing_bundle_query,"missingBundle":missing_bundle,"missingCandidate":missing_candidate,"historicalAfterNavigation":historical});
    if let Some(path) = std::env::var_os("CODESWITCH_LEARNING_DESKTOP_WIRE") {
        let bytes = serde_json::to_vec_pretty(&raw).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        file.write_all(&bytes).unwrap();
        file.sync_all().unwrap();
    }
}
