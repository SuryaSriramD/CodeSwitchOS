use super::*;
use crate::native_activity::{resources::tests::Fixture, NativeActivity, State as ActivityState};
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_workspace::source_control::ScmAction;

struct ScmFixture {
    native: Fixture,
    root: tempfile::TempDir,
    request: ScmOperationRequest,
    ledger: Arc<NativeActivity>,
    registry: owners::Registry,
}
impl ScmFixture {
    fn new() -> Self {
        let native = Fixture::new();
        let root = tempfile::tempdir().unwrap();
        git2::Repository::init(root.path()).unwrap();
        std::fs::write(root.path().join("file.txt"), "original\n").unwrap();
        let created = native
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Original SCM recovery scope".into(),
                    root_path: root.path().to_string_lossy().into(),
                },
            })
            .unwrap();
        let mut scope = ScmScope {
            expected_project_id: created.project.unwrap().id.parse().unwrap(),
            expected_project_revision: created.revision,
            repository_id: "original".into(),
        };
        let status = native
            .service
            .source_control_status(&native.session, &scope)
            .unwrap();
        scope.repository_id = status.repository_id;
        Self {
            native,
            root,
            request: ScmOperationRequest {
                scope,
                request_id: Uuid::new_v4(),
                state_token: status.git.state_token,
                action: ScmAction::Stage {
                    paths: vec!["file.txt".into()],
                },
            },
            ledger: NativeActivity::new(),
            registry: Arc::new(Mutex::new(owners::Owners::default())),
        }
    }
    fn lookup(&self) -> ScmOperationLookup {
        ScmOperationLookup {
            scope: self.request.scope.clone(),
            request_id: self.request.request_id,
        }
    }
    fn activity(
        &self,
        family: Family,
        id: Uuid,
        request: &impl serde::Serialize,
    ) -> workbench::Original {
        let workbench::Admission::New(pending) = workbench::admit(
            &self.ledger,
            family,
            id,
            self.request.scope.expected_project_id,
            request,
        )
        .unwrap() else {
            panic!("fresh original")
        };
        pending.bind_runtime(&self.native.runtime()).unwrap()
    }
    fn poll(&self, request: &ScmOperationLookup) -> workbench::Original {
        self.activity(Family::ScmRecovery, Uuid::new_v4(), &("recover", request))
    }
    fn started(&self) -> (owners::LiveOwner, SourceControlWork) {
        let activity = self.activity(Family::Scm, self.request.request_id, &self.request);
        let owners::Admission::New(owner) = owners::admit(&self.registry, self.request.request_id)
        else {
            panic!("fresh native owner")
        };
        owner.attach_activity(activity).unwrap();
        let work = self
            .native
            .service
            .prepare_source_control_operation(&self.native.session, &self.request)
            .unwrap()
            .work
            .unwrap();
        (owner, work)
    }
    fn complete(&self, lost_reply: bool) {
        let (owner, work) = self.started();
        let completion = self
            .native
            .service
            .observe_source_control_completion(&self.native.session, work)
            .unwrap();
        let result = owner.complete(completion, |original| {
            let saved = self
                .native
                .service
                .persist_source_control_completion(&self.native.session, original)
                .map_err(|e| e.to_string())?;
            if lost_reply {
                Err("fixture lost exact persistence reply".into())
            } else {
                Ok(saved)
            }
        });
        assert_eq!(result.is_err(), lost_reply);
    }
    fn index_content(&self) -> Vec<u8> {
        let repo = git2::Repository::open(self.root.path()).unwrap();
        let index = repo.index().unwrap();
        let entry = index.get_path(std::path::Path::new("file.txt"), 0).unwrap();
        let content = repo.find_blob(entry.id).unwrap().content().to_vec();
        content
    }
}

#[test]
fn repeated_exact_recovery_retires_only_poll_and_never_replays_original_git() {
    let f = ScmFixture::new();
    f.complete(false);
    std::fs::write(f.root.path().join("file.txt"), "later edit\n").unwrap();
    for _ in 0..8 {
        let request = f.lookup();
        let activity = f.poll(&request);
        let weak = Arc::downgrade(activity.resources());
        let capture = f.ledger.collect().unwrap();
        let before = capture.observe().unwrap();
        let result = perform(activity, request, Arc::clone(&f.registry))
            .unwrap()
            .unwrap();
        assert_eq!(result.phase, ScmOperationPhase::Succeeded);
        assert_eq!(f.index_content(), b"original\n");
        assert!(capture.revalidate(&before).is_err());
        let after = capture.observe().unwrap();
        assert_eq!(after.entries().len(), 1);
        assert_eq!(after.entries()[0].family, Family::Scm);
        assert_eq!(
            after.entries()[0].state,
            ActivityState::ReturnedRecoveryRequired
        );
        assert!(!after.missing_coverage().is_empty());
        drop(before);
        assert!(weak.upgrade().is_none());
        capture.reopen().unwrap();
    }
}

#[test]
fn live_unstarted_owner_survives_a_finished_exact_poll() {
    let f = ScmFixture::new();
    let (owner, work) = f.started();
    let resources = owners::resources(&f.registry, f.request.request_id).unwrap();
    let request = f.lookup();
    let result = perform(f.poll(&request), request, Arc::clone(&f.registry))
        .unwrap()
        .unwrap();
    assert_eq!(result.phase, ScmOperationPhase::Running);
    assert!(Arc::ptr_eq(
        &resources,
        &owners::resources(&f.registry, f.request.request_id).unwrap()
    ));
    let view = f.ledger.collect().unwrap().observe().unwrap();
    assert_eq!(view.entries().len(), 1);
    assert_eq!(view.entries()[0].state, ActivityState::Held);
    assert!(git2::Repository::open(f.root.path())
        .unwrap()
        .index()
        .unwrap()
        .is_empty());
    drop(work);
    drop(owner);
}

#[test]
fn lost_completion_ack_recovers_exact_receipt_but_keeps_original_process_activity() {
    let f = ScmFixture::new();
    f.complete(true);
    assert!(owners::contains(&f.registry, f.request.request_id));
    let request = f.lookup();
    let result = perform(f.poll(&request), request, Arc::clone(&f.registry))
        .unwrap()
        .unwrap();
    assert_eq!(result.phase, ScmOperationPhase::Succeeded);
    assert!(!owners::contains(&f.registry, f.request.request_id));
    let view = f.ledger.collect().unwrap().observe().unwrap();
    assert_eq!(view.entries().len(), 1);
    assert_eq!(view.entries()[0].family, Family::Scm);
    assert_eq!(
        view.entries()[0].state,
        ActivityState::ReturnedRecoveryRequired
    );
    assert_eq!(f.index_content(), b"original\n");
}

#[test]
fn matching_git_state_keeps_unknown_original_reserved_after_poll_retirement() {
    let f = ScmFixture::new();
    let (owner, work) = f.started();
    drop(
        f.native
            .service
            .observe_source_control_completion(&f.native.session, work)
            .unwrap(),
    );
    drop(owner);
    let request = f.lookup();
    let result = perform(f.poll(&request), request, Arc::clone(&f.registry))
        .unwrap()
        .unwrap();
    assert_eq!(result.phase, ScmOperationPhase::Unknown);
    assert!(!result.reconciliation.unwrap().evidence.settlement_verified);
    assert!(
        !f.native
            .service
            .source_control_status(&f.native.session, &f.request.scope)
            .unwrap()
            .writable
    );
    assert!(f
        .native
        .service
        .prepare_source_control_operation(&f.native.session, &f.request)
        .unwrap()
        .work
        .is_none());
    let view = f.ledger.collect().unwrap().observe().unwrap();
    assert_eq!(view.entries().len(), 1);
    assert_eq!(view.entries()[0].family, Family::Scm);
    assert_eq!(view.entries()[0].state, ActivityState::LostRecoveryRequired);
}

#[test]
fn missing_original_stale_scope_or_core_cannot_issue_a_poll_completion() {
    for change in ["missing", "scope", "core"] {
        let f = ScmFixture::new();
        f.complete(false);
        let mut request = f.lookup();
        if change == "missing" {
            request.request_id = Uuid::new_v4();
        }
        if change == "scope" {
            request.scope.expected_project_revision += 1;
        }
        let activity = f.poll(&request);
        if change == "core" {
            f.native.service.begin_execution_lifecycle().unwrap();
        }
        let result = perform(activity, request, Arc::clone(&f.registry));
        if change == "missing" {
            assert!(result.unwrap().is_none());
        } else {
            assert!(result.is_err());
        }
        let view = f.ledger.collect().unwrap().observe().unwrap();
        assert_eq!(view.entries().len(), 2);
        assert_eq!(
            view.entries()
                .iter()
                .find(|e| e.family == Family::ScmRecovery)
                .unwrap()
                .state,
            ActivityState::ReturnedRecoveryRequired
        );
    }
}

#[test]
fn saved_dto_and_lost_poll_proof_cannot_repeat_original_poll() {
    let f = ScmFixture::new();
    f.complete(false);
    let request = f.lookup();
    let mut original = f.poll(&request);
    let (view, proof) = observe(&mut original, &request, &f.registry).unwrap();
    assert!(proof.is_some());
    assert_eq!(
        serde_json::to_value(view).unwrap()["requestId"],
        request.request_id.to_string()
    );
    drop(proof);
    assert!(observe(&mut original, &request, &f.registry).is_err());
    drop(original);
    let view = f.ledger.collect().unwrap().observe().unwrap();
    assert_eq!(
        view.entries()
            .iter()
            .find(|e| e.family == Family::ScmRecovery)
            .unwrap()
            .state,
        ActivityState::LostRecoveryRequired
    );
}

#[test]
fn genuine_poll_completion_cannot_retire_a_different_original() {
    let f = ScmFixture::new();
    f.complete(false);
    let request = f.lookup();
    let mut first = f.poll(&request);
    let mut second = f.poll(&request);
    let (_, proof) = observe(&mut first, &request, &f.registry).unwrap();
    let (_, other) = observe(&mut second, &request, &f.registry).unwrap();
    drop(other);
    assert!(second.settle_scm_recovery(proof.unwrap()).is_err());
    drop(first);
    let view = f.ledger.collect().unwrap().observe().unwrap();
    assert_eq!(
        view.entries()
            .iter()
            .filter(|e| e.family == Family::ScmRecovery
                && e.state == ActivityState::LostRecoveryRequired)
            .count(),
        2
    );
}
