use super::*;
use crate::{
    learning::*,
    project_activity::{ProjectRunInput, RunOutcome},
    project_checks::*,
    project_history::*,
    Actor, Command, Operation,
};
use codeswitch_storage::Store;
struct Fixture {
    dir: tempfile::TempDir,
    database_path: PathBuf,
    _application_lock: Option<codeswitch_storage::RetainedApplicationLock>,
    root: PathBuf,
    service: CoordinatorService,
    session: CoreSession,
    blobs: BlobStore,
    project: Uuid,
    candidate: LearningCandidateRef,
}
impl Fixture {
    fn new() -> Self {
        Self::create(false)
    }
    fn with_provider_current() -> Self {
        Self::create(true)
    }
    fn create(provider_current: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (service, session, application_lock, database_path) = if provider_current {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            let (service, session, lock) =
                crate::connections::current::tests::fixture_service(dir.path(), &[81; 32]);
            service
                .install_runtime_policy(
                    Uuid::new_v4(),
                    &crate::runtime_policy::tests::sign(crate::runtime_policy::tests::payload(
                        1, true,
                    )),
                )
                .unwrap();
            (service, session, Some(lock), dir.path().join("projects.db"))
        } else {
            let database_path = dir.path().join("state.db");
            let service = CoordinatorService::new(Store::open(&database_path, &[81; 32]).unwrap());
            let session = service.begin_execution_lifecycle().unwrap();
            (service, session, None, database_path)
        };
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let repo = git2::Repository::init(&root).unwrap();
        std::fs::write(root.join("task.txt"), "original\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("task.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "baseline", &tree, &[])
            .unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[81; 32]).unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Learning fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let mut f = Self {
            dir,
            database_path,
            _application_lock: application_lock,
            root,
            service,
            session,
            blobs,
            project,
            candidate: LearningCandidateRef {
                project_id: project,
                proposal_id: Uuid::nil(),
                version: 0,
                candidate_digest: String::new(),
            },
        };
        f.candidate = f.stage(None);
        f.approve_check();
        f
    }
    fn stage(&self, previous: Option<LearningCandidateRef>) -> LearningCandidateRef {
        let revision = self.service.snapshot().unwrap().revision;
        let prepared=self.service.preview_project_history(&self.session,&HistoryPreviewRequest{expected_project_id:self.project,expected_project_revision:revision,format:HistoryInputFormat::Text,file_name:"evidence.txt".into(),content:format!("User observed that an explicit output format made this task easier to verify. This is historical input, not a measured improvement. Evidence {}",Uuid::new_v4())}).unwrap();
        let preview = prepared.view();
        let history = self
            .service
            .get_project_history(
                &self.session,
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
                &self.session,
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
                &self.blobs,
            )
            .unwrap();
        let read = self
            .service
            .read_project_history(
                &self.session,
                &HistoryReadRequest {
                    expected_project_id: self.project,
                    expected_project_revision: revision,
                    conversation_id: preview.documents[0].document_id,
                    raw_hash: preview.documents[0].raw_hash.clone(),
                    after: 0,
                    limit: 1,
                },
                &self.blobs,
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
            rationale: "Compare output instructions using actual provider runs and checks.".into(),
            confidence_basis_points: 5000,
            risk: LearningRisk::Low,
            content: LearningContent::MemoryAdd {
                text: "Write the exact expected task output and verify it before finishing.".into(),
            },
            evidence: vec![LearningEvidenceRequest::ImportedHistorySection {
                pin: read.sections[0].pin.clone(),
            }],
        };
        let prepared = self
            .service
            .learning()
            .prepare_user(&self.session, &draft, None, &self.blobs)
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
            .stage_user(&self.session, &request, Some(&prepared), &self.blobs)
            .unwrap();
        view.reference
    }
    fn approve_check(&self) {
        let request = |operation| {
            let revision = self.service.snapshot().unwrap().revision;
            let catalog = self
                .service
                .project_check_catalog(
                    &self.session,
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
                &self.session,
                &request(ProjectCheckOperation::Propose {
                    check_id: id,
                    expected_definition_revision: 0,
                    definition: CheckDefinition {
                        title: "Check output".into(),
                        purpose: "Check the explicit fixture result".into(),
                        kind: CheckKind::Test,
                        program: "/bin/sh".into(),
                        args: vec!["-c".into(), "test -f task.txt".into()],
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
                &self.session,
                &ProjectCheckCatalogRequest {
                    expected_project_id: self.project,
                    expected_project_revision: self.service.snapshot().unwrap().revision,
                },
            )
            .unwrap();
        let check = &catalog.checks[0];
        self.service
            .change_project_check_catalog(
                &self.session,
                &request(ProjectCheckOperation::Approve {
                    check_id: id,
                    definition_revision: check.version.revision,
                    definition_hash: check.version.hash.clone(),
                }),
            )
            .unwrap();
    }
    fn prepare(&self) -> LearningEvaluationView {
        // The real native metadata inspection proves currentness before a
        // fresh inventoried evaluation write; no fixture-only permission.
        let scope = LearningScope {
            expected_project_id: self.project,
            expected_project_revision: self.service.snapshot().unwrap().revision,
        };
        let mut inspection = self
            .service
            .prepare_learning_memory_inspection(&self.session, &scope, &self.candidate)
            .unwrap();
        for _ in 0..5000 {
            if inspection.progress().complete {
                break;
            }
            self.service
                .advance_learning_memory_inspection(&self.session, &mut inspection)
                .unwrap();
        }
        assert!(inspection.progress().complete);
        self.service
            .prepare_learning_evaluation(
                &self.session,
                &self.blobs,
                &PrepareLearningEvaluation {
                    id: Uuid::new_v4(),
                    candidate: self.candidate.clone(),
                    objective: "Write and verify a task result.".into(),
                    provider: Provider::Codex,
                },
                &self.dir.path().join("copies"),
            )
            .unwrap()
    }
    fn complete(
        &self,
        view: &LearningEvaluationView,
        arm: EvaluationArm,
        model: Option<&str>,
    ) -> (EvaluationRunGrant, String) {
        let (grant, frozen) = self.complete_without_publication(view, arm);
        self.service
            .record_evaluation_provider_evidence(
                &self.session,
                &self.blobs,
                &grant,
                EvaluationProviderEvidence {
                    runtime: Some("fixture-provider-1.0".into()),
                    model: model.map(str::to_owned),
                    output: format!("{arm:?} provider response"),
                },
            )
            .unwrap();
        (grant, frozen)
    }
    fn complete_without_publication(
        &self,
        view: &LearningEvaluationView,
        arm: EvaluationArm,
    ) -> (EvaluationRunGrant, String) {
        let grant = self
            .service
            .evaluation_run_grant(&self.session, self.project, view.id, arm)
            .unwrap();
        self.service
            .claim_evaluation_grant(&self.session, &grant)
            .unwrap();
        assert!(self
            .service
            .claim_evaluation_grant(&self.session, &grant)
            .is_err());
        let writer = self
            .service
            .reserve_working_copy_writer(&self.session, grant.working_copy(), grant.run_id())
            .unwrap();
        let run = self
            .service
            .register_project_run(
                &self.session,
                &writer,
                ProjectRunInput {
                    conversation_id: Uuid::new_v4().to_string(),
                    task_id: None,
                    parent_run_id: None,
                    provider: grant.provider(),
                    objective: grant.objective().into(),
                    depends_on: vec![],
                    parallel_enabled: false,
                },
            )
            .unwrap();
        assert_eq!(run.run_id, grant.run_id());
        assert!(self
            .service
            .try_start_project_run(&self.session, &run)
            .unwrap());
        let brief = self
            .service
            .prepare_project_brief(&self.session, &run, "native-test-turn")
            .unwrap();
        let frozen = self
            .service
            .evaluation_run_context(&self.session, run.run_id, &self.blobs)
            .unwrap()
            .unwrap();
        assert_eq!(brief.text, frozen);
        self.service
            .publish_project_decision(
                &self.session,
                self.project,
                "Live peer message must not enter evaluation",
            )
            .unwrap();
        assert_eq!(
            frozen,
            self.service
                .evaluation_run_context(&self.session, run.run_id, &self.blobs)
                .unwrap()
                .unwrap()
        );
        std::fs::write(
            writer.root_path.join("task.txt"),
            format!("{arm:?} output\n"),
        )
        .unwrap();
        self.service
            .finish_project_run(
                &self.session,
                &run,
                RunOutcome::Completed,
                "Fixture provider completed",
            )
            .unwrap();
        self.service
            .finish_direct_chat_writer(&self.session, &writer, true)
            .unwrap();
        (grant, frozen)
    }
    fn check(
        &self,
        view: &LearningEvaluationView,
        arm: EvaluationArm,
        pass: bool,
    ) -> LearningEvaluationView {
        let owner = self
            .service
            .begin_learning_evaluation_checks(
                &self.session,
                &self.blobs,
                self.project,
                view.id,
                arm,
                &self.dir.path().join("checks"),
            )
            .unwrap();
        let results = owner
            .checks
            .iter()
            .map(|check| {
                self.service
                    .learning_evaluation_check_preflight(&self.session, &owner, check)
                    .unwrap();
                PeerCheckResult {
                    check_id: check.check_id,
                    definition_hash: check.definition_hash.clone(),
                    authorization_generation: check.authorization_generation,
                    title: check.definition.title.clone(),
                    exit_code: Some(if pass { 0 } else { 1 }),
                    output: "Native receipt fixture; subprocess execution covered by desktop test"
                        .into(),
                    passed: pass,
                    settled: true,
                }
            })
            .collect();
        self.service
            .finish_learning_evaluation_checks(&self.session, &owner, results, true)
            .unwrap()
    }
}
#[test]
fn paired_evaluation_is_frozen_and_exact_promotion_and_rollback_are_explicit() {
    let f = Fixture::new();
    let view = f.prepare();
    assert!(f
        .service
        .promote_learning_evaluation(&f.session, f.project, view.id, &view.review_digest)
        .is_err());
    let (_, base) = f.complete(&view, EvaluationArm::Baseline, Some("fixture-model"));
    let (_, candidate) = f.complete(&view, EvaluationArm::Candidate, Some("fixture-model"));
    assert!(candidate.starts_with(&base));
    assert!(!base.contains("Write the exact expected task output"));
    assert!(candidate.contains("Write the exact expected task output"));
    assert_eq!(
        std::fs::read_to_string(f.root.join("task.txt")).unwrap(),
        "original\n"
    );
    f.check(&view, EvaluationArm::Baseline, false);
    let compared = f.check(&view, EvaluationArm::Candidate, true);
    assert_eq!(compared.phase, "evaluated");
    assert_eq!(
        f.service
            .active_learning_context(&f.session, f.project, &f.blobs)
            .unwrap(),
        ""
    );
    assert!(f
        .service
        .promote_learning_evaluation(&f.session, f.project, view.id, "wrong digest")
        .is_err());
    let promoted = f
        .service
        .promote_learning_evaluation(&f.session, f.project, view.id, &view.review_digest)
        .unwrap();
    assert!(promoted.selected.is_some());
    assert!(f
        .service
        .active_learning_context(&f.session, f.project, &f.blobs)
        .unwrap()
        .contains("exact expected"));
    let duplicate = f
        .service
        .promote_learning_evaluation(&f.session, f.project, view.id, &view.review_digest)
        .unwrap();
    assert_eq!(duplicate.revision, promoted.revision);
    assert!(f
        .service
        .rollback_learning_evaluation(&f.session, f.project, promoted.revision - 1)
        .is_err());
    let rolled = f
        .service
        .rollback_learning_evaluation(&f.session, f.project, promoted.revision)
        .unwrap();
    assert!(rolled.selected.is_none());
}
#[test]
fn missing_model_or_candidate_failure_never_claims_a_successful_comparison() {
    let f = Fixture::new();
    let view = f.prepare();
    f.complete(&view, EvaluationArm::Baseline, None);
    f.complete(&view, EvaluationArm::Candidate, Some("fixture-model"));
    f.check(&view, EvaluationArm::Baseline, true);
    let compared = f.check(&view, EvaluationArm::Candidate, true);
    assert_eq!(compared.phase, "inconclusive");
    assert!(f
        .service
        .promote_learning_evaluation(&f.session, f.project, view.id, &view.review_digest)
        .is_err());
}
#[test]
fn changed_candidate_and_unknown_admission_cannot_relaunch() {
    let f = Fixture::new();
    let view = f.prepare();
    let grant = f
        .service
        .evaluation_run_grant(&f.session, f.project, view.id, EvaluationArm::Baseline)
        .unwrap();
    f.service
        .claim_evaluation_grant(&f.session, &grant)
        .unwrap();
    f.service
        .mark_learning_run_unavailable(&f.session, f.project, view.id, EvaluationArm::Baseline)
        .unwrap();
    assert!(f
        .service
        .claim_evaluation_grant(&f.session, &grant)
        .is_err());
    let view = f.prepare();
    let grant = f
        .service
        .evaluation_run_grant(&f.session, f.project, view.id, EvaluationArm::Baseline)
        .unwrap();
    f.stage(Some(f.candidate.clone()));
    assert!(f
        .service
        .claim_evaluation_grant(&f.session, &grant)
        .is_err());
    assert!(f
        .service
        .active_learning(&f.session, f.project)
        .unwrap()
        .selected
        .is_none());
}

#[path = "learning_evaluation_publication_tests.rs"]
mod output_publication;

#[path = "learning_evaluation_lifecycle_tests.rs"]
mod lifecycle;

#[path = "learning_evaluation_check_materialization_tests.rs"]
pub(super) mod check_materialization;

#[path = "learning_evaluation_context_tests.rs"]
mod context_delivery;

#[path = "learning_memory_tests.rs"]
mod memory_controls;

#[path = "learning_memory_export_tests.rs"]
mod memory_export;

fn preparation_original_count(f: &Fixture) -> i64 {
    let c = rusqlite::Connection::open_with_flags(
        &f.database_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "51".repeat(32)))
        .unwrap();
    c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}
fn preparation_request(f: &Fixture) -> PrepareLearningEvaluation {
    PrepareLearningEvaluation {
        id: Uuid::new_v4(),
        candidate: f.candidate.clone(),
        objective: "A bounded preparation task".into(),
        provider: Provider::Codex,
    }
}
#[test]
fn stopped_or_expired_preparation_has_no_fresh_writes_or_copies() {
    use std::sync::{atomic::AtomicBool, Arc};
    use std::time::{Duration, Instant};
    let f = Fixture::new();
    let request = preparation_request(&f);
    let before = preparation_original_count(&f);
    for (stopped, deadline) in [
        (true, Instant::now() + Duration::from_secs(120)),
        (false, Instant::now()),
    ] {
        let control =
            LearningEvaluationPreparationControl::new(Arc::new(AtomicBool::new(stopped)), deadline)
                .unwrap();
        assert!(f
            .service
            .prepare_learning_evaluation_controlled(
                &f.session,
                &f.blobs,
                &request,
                &f.dir.path().join("never-created-copies"),
                &control
            )
            .is_err());
        assert!(!f.dir.path().join("never-created-copies").exists());
        assert_eq!(preparation_original_count(&f), before);
    }
}
#[test]
fn exact_preparation_history_recovers_before_stop_without_new_inspection_or_copy() {
    use std::sync::{atomic::AtomicBool, Arc};
    let f = Fixture::new();
    let view = f.prepare();
    let request = PrepareLearningEvaluation {
        id: view.id,
        candidate: view.candidate.clone(),
        objective: view.objective.clone(),
        provider: view.provider,
    };
    let before = preparation_original_count(&f);
    let control = LearningEvaluationPreparationControl::new(
        Arc::new(AtomicBool::new(true)),
        std::time::Instant::now(),
    )
    .unwrap();
    let recovered = f
        .service
        .prepare_learning_evaluation_controlled(
            &f.session,
            &f.blobs,
            &request,
            &f.dir.path().join("wrong-new-copy-path"),
            &control,
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(&recovered.view).unwrap(),
        serde_json::to_value(view).unwrap()
    );
    assert!(recovered.history_only);
    assert!(!f.dir.path().join("wrong-new-copy-path").exists());
    let mut changed = request;
    changed.objective.push('!');
    assert!(f
        .service
        .inspect_learning_evaluation_preparation_original(&f.session, &changed)
        .is_err());
    assert_eq!(preparation_original_count(&f), before);
}
#[test]
fn preparation_historical_reader_rejects_modified_public_ledger_without_new_writes() {
    let f = Fixture::new();
    let view = f.prepare();
    let request = PrepareLearningEvaluation {
        id: view.id,
        candidate: view.candidate.clone(),
        objective: view.objective.clone(),
        provider: view.provider,
    };
    let before = preparation_original_count(&f);
    let c = rusqlite::Connection::open(&f.database_path).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "51".repeat(32)))
        .unwrap();
    let encoded: String = c
        .query_row(
            "SELECT value_json FROM projections WHERE projection_key=?1",
            [key(f.project)],
            |r| r.get(0),
        )
        .unwrap();
    let mut ledger: serde_json::Value = serde_json::from_str(&encoded).unwrap();
    let record = ledger["records"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["view"]["id"] == view.id.to_string())
        .unwrap();
    record["view"]["objective"] = serde_json::json!("forged original objective");
    assert_eq!(
        c.execute(
            "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
            rusqlite::params![serde_json::to_string(&ledger).unwrap(), key(f.project)]
        )
        .unwrap(),
        1
    );
    drop(c);
    assert!(f
        .service
        .inspect_learning_evaluation_preparation_original(&f.session, &request)
        .is_err());
    assert_eq!(preparation_original_count(&f), before);
}

#[test]
fn later_phase_preparation_recovery_is_history_only_without_a_second_copy_or_claim() {
    use std::sync::{atomic::AtomicBool, Arc};
    let f = Fixture::new();
    let view = f.prepare();
    let grant = f
        .service
        .evaluation_run_grant(&f.session, f.project, view.id, EvaluationArm::Baseline)
        .unwrap();
    f.service
        .claim_evaluation_grant(&f.session, &grant)
        .unwrap();
    f.service
        .mark_learning_run_unavailable(&f.session, f.project, view.id, EvaluationArm::Baseline)
        .unwrap();
    let original = f
        .service
        .learning_evaluations(&f.session, f.project)
        .unwrap()
        .into_iter()
        .find(|v| v.id == view.id)
        .unwrap();
    assert_eq!(original.phase, "recoveryRequired");
    let before = preparation_original_count(&f);
    let request = PrepareLearningEvaluation {
        id: view.id,
        candidate: view.candidate,
        objective: view.objective,
        provider: view.provider,
    };
    let control = LearningEvaluationPreparationControl::new(
        Arc::new(AtomicBool::new(true)),
        std::time::Instant::now(),
    )
    .unwrap();
    let recovered = f
        .service
        .prepare_learning_evaluation_controlled(
            &f.session,
            &f.blobs,
            &request,
            &f.dir.path().join("never-recreated"),
            &control,
        )
        .unwrap();
    assert!(recovered.history_only);
    assert_eq!(
        serde_json::to_value(recovered.view).unwrap(),
        serde_json::to_value(original).unwrap()
    );
    assert!(f
        .service
        .claim_evaluation_grant(&f.session, &grant)
        .is_err());
    assert!(!f.dir.path().join("never-recreated").exists());
    assert_eq!(preparation_original_count(&f), before);
}
