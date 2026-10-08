use super::*;
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_storage::Store;
use codeswitch_workspace::source_control::ScmAction;

struct Fixture {
    dir: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    request: ScmOperationRequest,
    registry: owners::Registry,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        git2::Repository::init(&root).unwrap();
        std::fs::write(root.join("a.txt"), "original stage\n").unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(dir.path().join("store.db"), &[88; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let project = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "SCM completion fixture".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let scope = ScmScope {
            expected_project_id: project.project.unwrap().id.parse().unwrap(),
            expected_project_revision: project.revision,
            repository_id: "original".into(),
        };
        let status = service.source_control_status(&session, &scope).unwrap();
        let request = ScmOperationRequest {
            scope: ScmScope {
                repository_id: status.repository_id,
                ..scope
            },
            request_id: Uuid::new_v4(),
            state_token: status.git.state_token,
            action: ScmAction::Stage {
                paths: vec!["a.txt".into()],
            },
        };
        Self {
            dir,
            service,
            session,
            request,
            registry: Arc::new(Mutex::new(owners::Owners::default())),
        }
    }
    fn backend(&self) -> Backend {
        Backend {
            service: Arc::clone(&self.service),
            session: Arc::clone(&self.session),
            _lock: std::fs::File::create(self.dir.path().join("application.lock"))
                .unwrap()
                .into(),
        }
    }
    fn lookup(&self) -> ScmOperationLookup {
        ScmOperationLookup {
            scope: self.request.scope.clone(),
            request_id: self.request.request_id,
        }
    }
    fn completion(&self) -> (owners::LiveOwner, SourceControlCompletion) {
        let owners::Admission::New(owner) = owners::admit(&self.registry, self.request.request_id)
        else {
            panic!("fresh registry")
        };
        let work = self
            .service
            .prepare_source_control_operation(&self.session, &self.request)
            .unwrap()
            .work
            .unwrap();
        let completion = self
            .service
            .observe_source_control_completion(&self.session, work)
            .unwrap();
        (owner, completion)
    }
}

#[test]
fn original_poll_recovers_retained_completion_after_failed_store_reply() {
    let f = Fixture::new();
    let (owner, completion) = f.completion();
    assert!(owner
        .complete(completion, |_| Err("synthetic unavailable Store".into()))
        .is_err());
    drop(owner);
    assert!(owners::contains(&f.registry, f.request.request_id));
    // Repeated failure, even an invalid scope, must not retire the observation.
    let mut foreign = f.lookup();
    foreign.scope.repository_id = "foreign-copy".into();
    assert!(inspect_owned(&f.backend(), &foreign, &f.registry).is_err());
    assert!(owners::contains(&f.registry, f.request.request_id));
    let root = f.dir.path().join("repo");
    std::fs::write(root.join("a.txt"), "later human edit\n").unwrap();
    let result = inspect_owned(&f.backend(), &f.lookup(), &f.registry)
        .unwrap()
        .unwrap();
    assert_eq!(result.phase, ScmOperationPhase::Succeeded);
    assert!(!owners::contains(&f.registry, f.request.request_id));
    let repo = git2::Repository::open(root).unwrap();
    let index = repo.index().unwrap();
    let entry = index.get_path(std::path::Path::new("a.txt"), 0).unwrap();
    assert_eq!(
        repo.find_blob(entry.id).unwrap().content(),
        b"original stage\n"
    );
    assert_eq!(
        inspect_owned(&f.backend(), &f.lookup(), &f.registry)
            .unwrap()
            .unwrap(),
        result
    );
}

#[test]
fn registry_retains_lost_ack_and_removes_only_exact_saved_completion() {
    let f = Fixture::new();
    let (owner, completion) = f.completion();
    let mut saved = None;
    assert!(owner
        .complete(completion, |original| {
            saved = Some(
                f.service
                    .persist_source_control_completion(&f.session, original)
                    .unwrap(),
            );
            Err("synthetic lost acknowledgment".into())
        })
        .is_err());
    drop(owner);
    assert!(owners::contains(&f.registry, f.request.request_id));
    assert_eq!(
        inspect_owned(&f.backend(), &f.lookup(), &f.registry).unwrap(),
        saved
    );
    assert!(!owners::contains(&f.registry, f.request.request_id));
    assert!(f
        .service
        .prepare_source_control_operation(&f.session, &f.request)
        .unwrap()
        .work
        .is_none());
}

#[test]
fn full_registry_preserves_every_original_and_rejects_new_work_durably() {
    let f = Fixture::new();
    let (owner, completion) = f.completion();
    assert!(owner
        .complete(completion, |_| Err("pending original".into()))
        .is_err());
    drop(owner);
    let mut active = Vec::new();
    for _ in 1..owners::capacity() {
        let owners::Admission::New(owner) = owners::admit(&f.registry, Uuid::new_v4()) else {
            panic!("capacity")
        };
        active.push(owner);
    }
    let mut next = f.request.clone();
    next.request_id = Uuid::new_v4();
    let rejected = start_with_registry(f.backend(), next.clone(), Arc::clone(&f.registry)).unwrap();
    assert_eq!(rejected.phase, ScmOperationPhase::Failed);
    assert!(owners::contains(&f.registry, f.request.request_id));
    drop(active);
    let duplicate = start_with_registry(f.backend(), next, Arc::clone(&f.registry)).unwrap();
    assert_eq!(
        duplicate, rejected,
        "capacity retry cannot launch a rejected original"
    );
    let recovered = inspect_owned(&f.backend(), &f.lookup(), &f.registry)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.phase, ScmOperationPhase::Succeeded);
    assert!(!owners::contains(&f.registry, f.request.request_id));
}

#[test]
fn missing_native_token_keeps_matching_git_state_uncertain() {
    let f = Fixture::new();
    let (owner, completion) = f.completion();
    drop(completion);
    drop(owner);
    let result = inspect_owned(&f.backend(), &f.lookup(), &f.registry)
        .unwrap()
        .unwrap();
    assert_eq!(result.phase, ScmOperationPhase::Unknown);
    assert!(!result.reconciliation.unwrap().evidence.settlement_verified);
    assert!(
        !f.service
            .source_control_status(&f.session, &f.request.scope)
            .unwrap()
            .writable
    );
    assert!(f
        .service
        .prepare_source_control_operation(&f.session, &f.request)
        .unwrap()
        .work
        .is_none());
}

#[path = "source_control_activity_tests.rs"]
mod activity_tests;
