use super::*;
use crate::{
    execution::{ConnectionBinding, ExecutionCommand, ExecutionOperation, RunBindings},
    Actor, Command, Operation,
};
use codeswitch_providers::ProviderKind;
use codeswitch_workspace::source_control::ScmAction;
use std::path::Path;

struct Fixture {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    database: std::path::PathBuf,
    service: CoordinatorService,
    session: CoreSession,
    scope: ScmScope,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        init(&root);
        let database = dir.path().join("state.db");
        let service = CoordinatorService::new(Store::open(&database, &[67; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let snapshot = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Git fixture".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let scope = ScmScope {
            expected_project_id: snapshot.project.unwrap().id.parse().unwrap(),
            expected_project_revision: snapshot.revision,
            repository_id: "original".into(),
        };
        std::fs::write(root.join("a.txt"), "changed\n").unwrap();
        Self {
            _dir: dir,
            root,
            database,
            service,
            session,
            scope,
        }
    }
    fn request(&self, action: ScmAction) -> ScmOperationRequest {
        let status = self
            .service
            .source_control_status(&self.session, &self.scope)
            .unwrap();
        ScmOperationRequest {
            scope: ScmScope {
                repository_id: status.repository_id,
                ..self.scope.clone()
            },
            request_id: Uuid::new_v4(),
            state_token: status.git.state_token,
            action,
        }
    }
    fn lookup(&self, request: &ScmOperationRequest) -> ScmOperationLookup {
        ScmOperationLookup {
            scope: request.scope.clone(),
            request_id: request.request_id,
        }
    }
    fn run(&self, request: &ScmOperationRequest) -> ScmOperation {
        let prepared = self
            .service
            .prepare_source_control_operation(&self.session, request)
            .unwrap();
        self.service
            .run_source_control_operation(&self.session, prepared.work.unwrap())
            .unwrap()
    }
}
fn init(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    let repo = git2::Repository::init(root).unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "SCM Fixture").unwrap();
    config
        .set_str("user.email", "fixture@example.invalid")
        .unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
    std::fs::write(root.join("a.txt"), "original\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("a.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let sig = git2::Signature::now("SCM Fixture", "fixture@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "Initial fixture", &tree, &[])
        .unwrap();
}
fn reserve(
    store: &Store,
    session: &CoreSession,
    root: &Path,
) -> Result<crate::execution::ExecutionReceipt> {
    let authority = ExecutionAuthority::new(store);
    authority.execute(
        session,
        &ExecutionCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: authority.snapshot()?.revision,
            operation: ExecutionOperation::ReserveWriter {
                run_id: Uuid::new_v4(),
                root: root.into(),
                bindings: RunBindings {
                    assignment_id: Uuid::new_v4(),
                    assignment_generation: 1,
                    connection: ConnectionBinding {
                        id: Uuid::new_v4(),
                        generation: 1,
                        provider: ProviderKind::Codex,
                        account_fingerprint: "a".repeat(64),
                        runtime_version: "synthetic".into(),
                        configuration_digest: "b".repeat(64),
                    },
                    supervisor: None,
                    policy_revision: 1,
                    runner_instance: Uuid::new_v4(),
                },
            },
        },
    )
}
#[test]
fn metadata_catalogue_ignores_dirty_content_but_retains_agent_ownership_and_scope() {
    let f = Fixture::new();
    std::fs::File::create(f.root.join("large-untracked.bin"))
        .unwrap()
        .set_len(65 * 1024 * 1024)
        .unwrap();
    assert!(f
        .service
        .source_control_status(&f.session, &f.scope)
        .is_err());
    let copies = f
        .service
        .source_control_working_copies(&f.session, &f.scope)
        .unwrap();
    assert_eq!(copies.len(), 1);
    assert!(copies[0].writable);
    assert_eq!(copies[0].working_copy_id.as_deref(), Some("original"));
    reserve(&f.service.store, &f.session, &f.root).unwrap();
    let owned = f
        .service
        .source_control_working_copies(&f.session, &f.scope)
        .unwrap();
    assert_eq!(owned.len(), 1);
    assert!(!owned[0].writable);
    assert!(owned[0]
        .blocked_reason
        .as_deref()
        .unwrap()
        .contains("owns this copy"));
    let mut stale = f.scope.clone();
    stale.expected_project_revision += 1;
    assert!(f
        .service
        .source_control_working_copies(&f.session, &stale)
        .is_err());
}

#[test]
fn current_project_alias_opaque_ids_diff_and_wire_contract() {
    let f = Fixture::new();
    let status = f
        .service
        .source_control_status(&f.session, &f.scope)
        .unwrap();
    assert_ne!(status.repository_id, "original");
    assert!(status.writable);
    assert_eq!(status.git.working_copies[0].kind, "original");
    let mut scope = f.scope.clone();
    scope.repository_id = status.repository_id.clone();
    let diff = f
        .service
        .source_control_diff(
            &f.session,
            &ScmDiffRequest {
                scope: scope.clone(),
                state_token: status.git.state_token.clone(),
                path: "a.txt".into(),
                layer: codeswitch_workspace::source_control::ScmLayer::Working,
            },
        )
        .unwrap();
    assert!(diff.git.patch.contains("changed"));
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let operation = f.run(&request);
    assert_eq!(operation.phase, ScmOperationPhase::Succeeded);
    let wire = serde_json::json!({"status":status,"diff":diff,"operation":operation});
    std::fs::write(
        "/tmp/codeswitchos-scm-wire.json",
        serde_json::to_vec_pretty(&wire).unwrap(),
    )
    .unwrap();
    scope.repository_id = "../../outside".into();
    assert!(f.service.source_control_status(&f.session, &scope).is_err());
    scope = f.scope.clone();
    scope.expected_project_revision += 1;
    assert!(f.service.source_control_status(&f.session, &scope).is_err());
    scope = f.scope.clone();
    scope.expected_project_id = Uuid::new_v4();
    assert!(f.service.source_control_status(&f.session, &scope).is_err());
}
#[test]
fn durable_intent_and_exact_duplicate_never_issue_second_owner() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    assert_eq!(
        load(&f.service.store, request.request_id)
            .unwrap()
            .unwrap()
            .stage,
        Stage::Intent
    );
    assert!(git2::Repository::open(&f.root)
        .unwrap()
        .statuses(None)
        .unwrap()
        .iter()
        .any(|s| s.status().is_wt_modified()));
    let duplicate = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    assert!(duplicate.work.is_none());
    let mut changed = request.clone();
    changed.action = ScmAction::Stage {
        paths: vec!["other".into()],
    };
    assert!(f
        .service
        .prepare_source_control_operation(&f.session, &changed)
        .is_err());
    let done = f
        .service
        .run_source_control_operation(&f.session, prepared.work.unwrap())
        .unwrap();
    let duplicate = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    assert!(duplicate.work.is_none());
    assert_eq!(duplicate.operation, done);
    assert!(
        f.service
            .source_control_status(&f.session, &f.scope)
            .unwrap()
            .writable
    );
}
#[test]
fn lost_commit_response_and_restart_never_replay_commit() {
    let f = Fixture::new();
    assert_eq!(
        f.run(&f.request(ScmAction::Stage {
            paths: vec!["a.txt".into()]
        }))
        .phase,
        ScmOperationPhase::Succeeded
    );
    let request = f.request(ScmAction::Commit {
        message: "Exact single human commit".into(),
    });
    let done = f.run(&request);
    assert_eq!(done.phase, ScmOperationPhase::Succeeded);
    let repo = git2::Repository::open(&f.root).unwrap();
    let head = repo.head().unwrap().target().unwrap();
    let session = f.service.begin_execution_lifecycle().unwrap();
    assert_eq!(
        f.service
            .source_control_operation(&session, &f.lookup(&request))
            .unwrap()
            .unwrap(),
        done
    );
    assert!(f
        .service
        .prepare_source_control_operation(&session, &request)
        .unwrap()
        .work
        .is_none());
    assert_eq!(repo.head().unwrap().target().unwrap(), head);
    assert_eq!(
        repo.find_commit(head)
            .unwrap()
            .parent(0)
            .unwrap()
            .parent_count(),
        0
    );
}
#[test]
fn restart_unstarted_intent_is_provably_not_launched_and_old_work_is_fenced() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    let next = f.service.begin_execution_lifecycle().unwrap();
    let result = f
        .service
        .source_control_operation(&next, &f.lookup(&request))
        .unwrap()
        .unwrap();
    assert_eq!(result.phase, ScmOperationPhase::Failed);
    assert!(f
        .service
        .run_source_control_operation(&f.session, prepared.work.unwrap())
        .is_err());
    assert!(
        f.service
            .source_control_status(&next, &f.scope)
            .unwrap()
            .writable
    );
    assert!(git2::Repository::open(&f.root)
        .unwrap()
        .statuses(None)
        .unwrap()
        .iter()
        .any(|s| s.status().is_wt_modified()));
}
#[test]
fn restart_after_launch_intent_stays_unknown_and_blocks_new_writers() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Push {
        remote: "origin".into(),
        branch: "main".into(),
        set_upstream: false,
    });
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    drop(
        f.service
            .claim_source_control(&f.session, prepared.work.as_ref().unwrap())
            .unwrap(),
    );
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert_eq!(
        f.service
            .source_control_operation(&next, &f.lookup(&request))
            .unwrap()
            .unwrap()
            .phase,
        ScmOperationPhase::Unknown
    );
    assert!(
        !f.service
            .source_control_status(&next, &f.scope)
            .unwrap()
            .writable
    );
    assert!(reserve(&f.service.store, &next, &f.root).is_err());
    assert!(f
        .service
        .prepare_source_control_operation(&next, &request)
        .unwrap()
        .work
        .is_none());
}
#[test]
fn both_sides_exclude_prepared_worker_and_scm_but_disjoint_worker_does_not_block() {
    let f = Fixture::new();
    let other = f._dir.path().join("independent");
    std::fs::create_dir(&other).unwrap();
    reserve(&f.service.store, &f.session, &other).unwrap();
    assert!(
        f.service
            .source_control_status(&f.session, &f.scope)
            .unwrap()
            .writable
    );
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    assert!(reserve(&f.service.store, &f.session, &f.root).is_err());
    assert_eq!(
        f.service
            .run_source_control_operation(&f.session, prepared.work.unwrap())
            .unwrap()
            .phase,
        ScmOperationPhase::Succeeded
    );
    reserve(&f.service.store, &f.session, &f.root).unwrap();
    let status = f
        .service
        .source_control_status(&f.session, &f.scope)
        .unwrap();
    assert!(!status.writable);
    assert!(!status.git.entries.is_empty());
    let next = ScmOperationRequest {
        scope: f.scope.clone(),
        request_id: Uuid::new_v4(),
        state_token: status.git.state_token,
        action: ScmAction::Unstage {
            paths: vec!["a.txt".into()],
        },
    };
    assert_eq!(
        f.service
            .prepare_source_control_operation(&f.session, &next)
            .unwrap()
            .operation
            .phase,
        ScmOperationPhase::Failed
    );
}
#[test]
fn independent_store_race_can_reserve_only_one_scm_owner() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let other = CoordinatorService::new(Store::open(&f.database, &[67; 32]).unwrap());
    let mut second = request.clone();
    second.request_id = Uuid::new_v4();
    let barrier = std::sync::Barrier::new(2);
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            f.service
                .prepare_source_control_operation(&f.session, &request)
        });
        let b = scope.spawn(|| {
            barrier.wait();
            other.prepare_source_control_operation(&f.session, &second)
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(
        a.as_ref().is_ok_and(|p| p.work.is_some()),
        b.as_ref().is_ok_and(|p| p.work.is_some())
    );
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .scm_runs
            .len(),
        1
    );
}
#[test]
fn scope_and_state_are_rechecked_at_launch_before_mutation() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    std::fs::write(f.root.join("a.txt"), "newer edit\n").unwrap();
    let result = f
        .service
        .run_source_control_operation(&f.session, prepared.work.unwrap())
        .unwrap();
    assert_eq!(result.phase, ScmOperationPhase::Failed);
    assert!(git2::Repository::open(&f.root)
        .unwrap()
        .statuses(None)
        .unwrap()
        .iter()
        .any(|s| s.status().is_wt_modified()));
    assert!(
        f.service
            .source_control_status(&f.session, &f.scope)
            .unwrap()
            .writable
    );
}
#[test]
fn same_core_owner_loss_is_unknown_after_started_without_replaying() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Commit {
        message: "Do not replay".into(),
    });
    let work = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap()
        .work
        .unwrap();
    drop(f.service.claim_source_control(&f.session, &work).unwrap());
    f.service
        .source_control_owner_ended(&f.session, &f.lookup(&request))
        .unwrap();
    assert_eq!(
        f.service
            .source_control_operation(&f.session, &f.lookup(&request))
            .unwrap()
            .unwrap()
            .phase,
        ScmOperationPhase::Unknown
    );
    assert!(
        !f.service
            .source_control_status(&f.session, &f.scope)
            .unwrap()
            .writable
    );
}
#[test]
fn request_wire_uses_exact_flattened_scope_and_rejects_paths_as_authority() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let mut json = serde_json::to_value(&request).unwrap();
    assert!(json.get("expectedProjectId").is_some());
    assert!(json.get("scope").is_none());
    let decoded: ScmOperationRequest = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(decoded.request_id, request.request_id);
    json["rootPath"] = serde_json::json!("/tmp/forged");
    assert!(serde_json::from_value::<ScmOperationRequest>(json).is_err());
}
#[test]
fn stale_click_has_durable_failed_receipt_and_no_reservation() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    std::fs::write(f.root.join("a.txt"), "concurrent human edit\n").unwrap();
    let result = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    assert_eq!(result.operation.phase, ScmOperationPhase::Failed);
    assert!(result.work.is_none());
    assert_eq!(
        f.service
            .source_control_operation(&f.session, &f.lookup(&request))
            .unwrap()
            .unwrap(),
        result.operation
    );
    assert!(ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap()
        .scm_runs
        .is_empty());
    assert!(
        f.service
            .source_control_status(&f.session, &f.scope)
            .unwrap()
            .writable
    );
}
#[test]
fn restart_status_discovers_original_request_and_current_revision_lookup() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    drop(
        f.service
            .claim_source_control(&f.session, prepared.work.as_ref().unwrap())
            .unwrap(),
    );
    let next = f.service.begin_execution_lifecycle().unwrap();
    let status = f.service.source_control_status(&next, &f.scope).unwrap();
    let pending = status.pending_operation.unwrap();
    assert_eq!(pending.request.request_id, request.request_id);
    assert_eq!(pending.operation.phase, ScmOperationPhase::Unknown);
    assert!(!status.writable);
    let lookup = ScmOperationLookup {
        scope: ScmScope {
            repository_id: status.repository_id,
            ..f.scope.clone()
        },
        request_id: request.request_id,
    };
    assert_eq!(
        f.service
            .source_control_operation(&next, &lookup)
            .unwrap()
            .unwrap(),
        pending.operation
    );
}
#[test]
fn linked_worktrees_share_ownership_and_late_linked_alias_cannot_reserve() {
    let f = Fixture::new();
    let linked = f._dir.path().join("linked");
    let output = std::process::Command::new("/usr/bin/git")
        .args(["worktree", "add", "--detach"])
        .arg(&linked)
        .arg("HEAD")
        .current_dir(&f.root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status = f
        .service
        .source_control_status(&f.session, &f.scope)
        .unwrap();
    assert_eq!(status.git.working_copies.len(), 2);
    let copy = status
        .git
        .working_copies
        .iter()
        .find(|copy| copy.kind == "worktree")
        .unwrap();
    let scope = ScmScope {
        repository_id: copy.id.clone(),
        ..f.scope.clone()
    };
    assert!(
        f.service
            .source_control_status(&f.session, &scope)
            .unwrap()
            .writable
    );
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let _prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    assert!(
        !f.service
            .source_control_status(&f.session, &scope)
            .unwrap()
            .writable
    );
    assert!(reserve(&f.service.store, &f.session, &linked).is_err());
    // External Git can add a worktree after catalog observation; local alias verification
    // still prevents a cooperating application writer from reserving shared metadata.
    let late = f._dir.path().join("late");
    let output = std::process::Command::new("/usr/bin/git")
        .args(["worktree", "add", "--detach"])
        .arg(&late)
        .arg("HEAD")
        .current_dir(&f.root)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(reserve(&f.service.store, &f.session, &late).is_err());
}
#[test]
fn tampered_operation_projection_cannot_release_an_owner() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let _work = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    let key = key(request.request_id);
    let mut projection = f.service.store.load_projection(&key).unwrap().unwrap();
    projection.value["view"]["phase"] = serde_json::json!("succeeded");
    f.service
        .store
        .commit(
            &key,
            projection.revision,
            "synthetic-corrupt-projection",
            &projection.value,
            &[],
        )
        .unwrap();
    assert!(f
        .service
        .source_control_operation(&f.session, &f.lookup(&request))
        .is_err());
    assert!(ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .is_err());
}
#[test]
fn foreign_copy_lookup_cannot_reconcile_or_release_an_intent() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let _work = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    let mut foreign = f.lookup(&request);
    foreign.scope.repository_id = "foreign-copy".into();
    assert!(f
        .service
        .source_control_owner_ended(&f.session, &foreign)
        .is_err());
    assert!(f
        .service
        .source_control_operation(&f.session, &foreign)
        .is_err());
    assert_eq!(
        load(&f.service.store, request.request_id)
            .unwrap()
            .unwrap()
            .stage,
        Stage::Intent
    );
}

#[path = "completion_tests.rs"]
mod completion_tests;
#[path = "reconciliation_tests.rs"]
mod reconciliation_tests;

#[path = "reconciliation_lifecycle_tests.rs"]
mod reconciliation_lifecycle_tests;

#[path = "retained_work_tests.rs"]
mod retained_work_tests;

#[path = "content_read_tests.rs"]
mod content_read_tests;

#[path = "receipt_publication_tests.rs"]
mod receipt_publication_tests;

#[path = "native_read_tests.rs"]
mod native_read_tests;

#[path = "../source_control_worktree_read_tests.rs"]
mod worktree_read_tests;

#[path = "../source_control_history_read_tests.rs"]
mod history_read_tests;

#[path = "../source_control_repository_read_tests.rs"]
mod repository_read_tests;
