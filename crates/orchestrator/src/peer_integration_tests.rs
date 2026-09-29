use super::*;
use crate::{
    project_activity::{ProjectRunInput, RunOutcome},
    Actor, Command, Operation, Provider,
};
use codeswitch_storage::Store;

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    service: CoordinatorService,
    session: CoreSession,
    project: Uuid,
    blobs: BlobStore,
    copies: Vec<crate::working_copy::ResolvedWorkingCopy>,
}
impl Fixture {
    fn new(count: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let repo = git2::Repository::init(&root).unwrap();
        std::fs::write(root.join("a.txt"), "original a\n").unwrap();
        std::fs::write(root.join("b.txt"), "original b\n").unwrap();
        let mut index = repo.index().unwrap();
        index
            .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "baseline", &tree, &[])
            .unwrap();
        std::fs::write(root.join("a.txt"), "preexisting dirty a\n").unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[71; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Integration fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let copies = service
            .create_agent_working_copies(&session, project, &dir.path().join("copies"), count)
            .unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[71; 32]).unwrap();
        Self {
            dir,
            root,
            service,
            session,
            project,
            blobs,
            copies,
        }
    }
    fn complete(&self, index: usize, edit: impl FnOnce(&Path)) -> Uuid {
        let copy = &self.copies[index];
        let writer = self
            .service
            .reserve_working_copy_writer(&self.session, &copy.binding, Uuid::new_v4())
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
                    provider: Provider::Codex,
                    objective: "Fixture change".into(),
                    depends_on: vec![],
                    parallel_enabled: false,
                },
            )
            .unwrap();
        assert!(self
            .service
            .try_start_project_run(&self.session, &run)
            .unwrap());
        edit(&copy.root);
        self.service
            .finish_project_run(
                &self.session,
                &run,
                RunOutcome::Completed,
                "Fixture completed",
            )
            .unwrap();
        self.service
            .finish_direct_chat_writer(&self.session, &writer, true)
            .unwrap();
        run.run_id
    }
    fn prepare(&self, runs: &[Uuid]) -> Result<PeerIntegrationView> {
        self.service.prepare_peer_integration(
            &self.session,
            &self.blobs,
            self.project,
            runs,
            &self.dir.path().join("integrations"),
        )
    }
    fn apply(&self, view: &PeerIntegrationView) -> Result<PeerIntegrationView> {
        self.service.apply_peer_integration(
            &self.session,
            &self.blobs,
            self.project,
            view.id,
            view.digest.as_deref().unwrap(),
        )
    }
}

#[test]
fn completed_results_preserve_current_user_edits_branch_and_index() {
    let f = Fixture::new(2);
    let one = f.complete(0, |root| {
        std::fs::write(root.join("b.txt"), "worker b\n").unwrap()
    });
    let two = f.complete(1, |root| {
        std::fs::write(root.join("new.txt"), "worker new\n").unwrap();
        std::fs::write(root.join("binary.bin"), [0, 1, 2, 255]).unwrap();
    });
    std::fs::write(f.root.join("a.txt"), "new user change\n").unwrap();
    let repo = git2::Repository::open(&f.root).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("a.txt")).unwrap();
    index.write().unwrap();
    let head = repo.head().unwrap().target();
    let index_before = std::fs::read(f.root.join(".git/index")).unwrap();
    let view = f.prepare(&[one, two]).unwrap();
    assert_eq!(view.phase, "ready");
    assert_eq!(
        std::fs::read_to_string(f.root.join("b.txt")).unwrap(),
        "original b\n"
    );
    assert!(!view.changed_paths.contains(&"a.txt".into()));
    let preview = f
        .service
        .peer_integration_file(&f.session, &f.blobs, f.project, view.id, "b.txt")
        .unwrap();
    assert_eq!(preview.before.as_deref(), Some("original b\n"));
    assert_eq!(preview.after.as_deref(), Some("worker b\n"));
    let applied = f.apply(&view).unwrap();
    assert_eq!(applied.phase, "applied");
    assert_eq!(
        std::fs::read_to_string(f.root.join("a.txt")).unwrap(),
        "new user change\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.root.join("b.txt")).unwrap(),
        "worker b\n"
    );
    assert_eq!(
        std::fs::read(f.root.join("binary.bin")).unwrap(),
        [0, 1, 2, 255]
    );
    assert_eq!(repo.head().unwrap().target(), head);
    assert_eq!(
        std::fs::read(f.root.join(".git/index")).unwrap(),
        index_before
    );
    std::fs::write(f.root.join("b.txt"), "later edit\n").unwrap();
    assert_eq!(f.apply(&view).unwrap().phase, "applied");
    assert_eq!(
        std::fs::read_to_string(f.root.join("b.txt")).unwrap(),
        "later edit\n"
    );
    let record = load(&f.service, view.id).unwrap();
    assert!(!record.claims.is_empty());
    assert_eq!(record.claims.len(), record.observations.len());
    assert!(!record.before_images.is_empty());
}

#[test]
fn overlapping_results_and_current_original_are_conflicts() {
    let f = Fixture::new(2);
    let one = f.complete(0, |root| {
        std::fs::write(root.join("b.txt"), "worker one\n").unwrap()
    });
    let two = f.complete(1, |root| {
        std::fs::write(root.join("b.txt"), "worker two\n").unwrap()
    });
    let conflict = f.prepare(&[one, two]).unwrap();
    assert_eq!(conflict.phase, "conflicts");
    assert!(conflict.conflicts[0].contains("b.txt"));
    std::fs::write(f.root.join("b.txt"), "user change\n").unwrap();
    let conflict = f.prepare(&[one]).unwrap();
    assert_eq!(conflict.phase, "conflicts");
    assert_eq!(
        std::fs::read_to_string(f.root.join("b.txt")).unwrap(),
        "user change\n"
    );
}

#[test]
fn apply_rejects_stale_review_foreign_run_active_owner_and_interrupted_journal() {
    let f = Fixture::new(1);
    assert!(f.prepare(&[Uuid::new_v4()]).is_err());
    let one = f.complete(0, |root| {
        std::fs::write(root.join("b.txt"), "worker\n").unwrap()
    });
    let held = f
        .service
        .reserve_working_copy_writer(&f.session, &f.copies[0].binding, Uuid::new_v4())
        .unwrap();
    assert!(f.prepare(&[one]).is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &held, true)
        .unwrap();
    let view = f.prepare(&[one]).unwrap();
    assert!(f
        .service
        .apply_peer_integration(&f.session, &f.blobs, f.project, view.id, "wrong digest")
        .is_err());
    std::fs::write(f.root.join("unrelated-new.txt"), "late edit").unwrap();
    assert!(f.apply(&view).is_err());
    assert_eq!(
        std::fs::read_to_string(f.root.join("b.txt")).unwrap(),
        "original b\n"
    );
    let view = f.prepare(&[one]).unwrap();
    let mut record = load(&f.service, view.id).unwrap();
    record.view.phase = "applying".into();
    save(&f.service, &f.session, &mut record, None).unwrap();
    assert!(f.apply(&view).is_err());
    assert_eq!(
        std::fs::read_to_string(f.root.join("b.txt")).unwrap(),
        "original b\n"
    );
}

#[test]
fn approved_checks_bind_actual_results_to_candidate_and_authorization() {
    use crate::project_checks::*;
    let f = Fixture::new(1);
    let run = f.complete(0, |root| {
        std::fs::write(root.join("b.txt"), "worker\n").unwrap()
    });
    let review = f.prepare(&[run]).unwrap();
    let check_id = Uuid::new_v4();
    let view = || {
        let snapshot = f.service.snapshot().unwrap();
        f.service
            .project_check_catalog(
                &f.session,
                &ProjectCheckCatalogRequest {
                    expected_project_id: f.project,
                    expected_project_revision: snapshot.revision,
                },
            )
            .unwrap()
    };
    let mutate = |operation| {
        let catalog = view();
        f.service
            .change_project_check_catalog(
                &f.session,
                &ProjectCheckMutationRequest {
                    command_id: Uuid::new_v4(),
                    expected_project_id: f.project,
                    expected_project_revision: catalog.project_revision,
                    expected_catalog_revision: catalog.catalog_revision,
                    operation,
                },
            )
            .unwrap()
    };
    mutate(ProjectCheckOperation::Propose {
        check_id,
        expected_definition_revision: 0,
        definition: CheckDefinition {
            title: "Fixture check".into(),
            purpose: "Verify immutable candidate".into(),
            kind: CheckKind::Test,
            program: "/usr/bin/true".into(),
            args: vec![],
            relative_cwd: ".".into(),
            timeout_ms: 5000,
            target: CheckTarget::Integration,
            required_environment_names: vec![],
            network: CheckNetwork::Denied,
        },
    });
    let check = view().checks.remove(0);
    mutate(ProjectCheckOperation::Approve {
        check_id,
        definition_revision: check.version.revision,
        definition_hash: check.version.hash.clone(),
    });
    assert!(f.apply(&review).is_err());
    let owner = f
        .service
        .begin_peer_integration_checks(
            &f.session,
            &f.blobs,
            f.project,
            review.id,
            review.digest.as_deref().unwrap(),
            &f.dir.path().join("checks"),
        )
        .unwrap();
    assert_ne!(owner.root, f.root);
    assert_eq!(
        std::fs::read_to_string(owner.root.join("b.txt")).unwrap(),
        "worker\n"
    );
    f.service
        .peer_integration_check_preflight(&f.session, &owner, &owner.checks[0])
        .unwrap();
    let result = PeerCheckResult {
        check_id,
        definition_hash: owner.checks[0].definition_hash.clone(),
        authorization_generation: owner.checks[0].authorization_generation,
        title: "Fixture check".into(),
        exit_code: Some(0),
        output: "native receipt fixture".into(),
        passed: true,
        settled: true,
    };
    let mut malformed = result.clone();
    malformed.exit_code = Some(1);
    assert!(f
        .service
        .finish_peer_integration_checks(&f.session, &owner, vec![malformed], true)
        .is_err());
    assert!(f
        .service
        .finish_peer_integration_checks(
            &f.session,
            &owner,
            vec![result.clone(), result.clone()],
            true
        )
        .is_err());
    let ready = f
        .service
        .finish_peer_integration_checks(&f.session, &owner, vec![result], true)
        .unwrap();
    assert_eq!(ready.phase, "ready");
    mutate(ProjectCheckOperation::Disable {
        check_id,
        definition_revision: check.version.revision,
        definition_hash: check.version.hash.clone(),
    });
    mutate(ProjectCheckOperation::Approve {
        check_id,
        definition_revision: check.version.revision,
        definition_hash: check.version.hash.clone(),
    });
    assert!(
        f.apply(&ready).is_err(),
        "reapproval must invalidate the prior authorization receipt"
    );
    let owner = f
        .service
        .begin_peer_integration_checks(
            &f.session,
            &f.blobs,
            f.project,
            review.id,
            review.digest.as_deref().unwrap(),
            &f.dir.path().join("checks"),
        )
        .unwrap();
    let result = PeerCheckResult {
        check_id,
        definition_hash: owner.checks[0].definition_hash.clone(),
        authorization_generation: owner.checks[0].authorization_generation,
        title: "Fixture check".into(),
        exit_code: Some(0),
        output: "native receipt fixture".into(),
        passed: true,
        settled: true,
    };
    std::fs::write(owner.root.join("b.txt"), "test changed reviewed bytes").unwrap();
    let ready = f
        .service
        .finish_peer_integration_checks(&f.session, &owner, vec![result], true)
        .unwrap();
    assert!(
        f.apply(&ready).is_err(),
        "modified check content must not certify the immutable review"
    );
}

#[test]
fn restored_review_cannot_inspect_apply_or_check_old_store_candidate() {
    let f = Fixture::new(1);
    let run = f.complete(0, |root| {
        std::fs::write(root.join("b.txt"), "worker from old store\n").unwrap()
    });
    let view = f.prepare(&[run]).unwrap();
    let candidate = view.candidate_path.as_ref().unwrap();
    let candidate_before = std::fs::read(candidate.join("b.txt")).unwrap();
    let restored = CoordinatorService::new_for_application(
        Store::open(f.dir.path().join("store.db"), &[71; 32]).unwrap(),
        f.dir.path().join("restored-workspace"),
    )
    .unwrap();
    let denied = restored
        .peer_integration_file(&f.session, &f.blobs, f.project, view.id, "b.txt")
        .err()
        .unwrap()
        .to_string();
    assert!(denied.contains("another application store"), "{denied}");
    assert!(restored
        .apply_peer_integration(
            &f.session,
            &f.blobs,
            f.project,
            view.id,
            view.digest.as_deref().unwrap()
        )
        .is_err());
    assert!(restored
        .begin_peer_integration_checks(
            &f.session,
            &f.blobs,
            f.project,
            view.id,
            view.digest.as_deref().unwrap(),
            &f.dir.path().join("restored-workspace/checks")
        )
        .is_err());
    assert_eq!(
        std::fs::read(candidate.join("b.txt")).unwrap(),
        candidate_before
    );
    assert_eq!(
        std::fs::read_to_string(f.root.join("b.txt")).unwrap(),
        "original b\n"
    );
    // An interrupted before-effect path may not exist. Recovery only changes
    // encrypted bookkeeping; it must not inspect that path or restore authority.
    let mut interrupted = load(&f.service, view.id).unwrap();
    interrupted.view.phase = "checking".into();
    interrupted.view.candidate_path = Some(f.dir.path().join("never-created-candidate"));
    save(&f.service, &f.session, &mut interrupted, None).unwrap();
    restored
        .mark_peer_checks_interrupted(&f.session, f.project, view.id)
        .unwrap();
    assert_eq!(
        load(&restored, view.id).unwrap().view.phase,
        "recoveryRequired"
    );
}
