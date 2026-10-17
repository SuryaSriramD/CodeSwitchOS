use super::*;
use crate::{Actor, Command, Operation};
use codeswitch_storage::Store;

struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    scope: DevelopmentScope,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[42; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Development".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        Self {
            dir,
            service,
            session,
            scope: DevelopmentScope {
                expected_project_id: state.project.unwrap().id.parse().unwrap(),
                expected_project_revision: state.revision,
            },
        }
    }
    fn graph(&self) -> DevelopmentGraph {
        self.service
            .development_graph(&self.session, &self.scope)
            .unwrap()
    }
    fn update(&self, operation: DevelopmentOperation) -> Result<DevelopmentGraph> {
        self.service.update_development_graph(
            &self.session,
            &DevelopmentCommand {
                command_id: Uuid::new_v4().to_string(),
                scope: self.scope.clone(),
                expected_revision: self.graph().revision,
                operation,
            },
        )
    }
    fn add(&self, tasks: Vec<DevelopmentTaskInput>) -> DevelopmentGraph {
        self.update(DevelopmentOperation::AddTasks { tasks })
            .unwrap()
    }
    fn reserve(&self) -> Vec<DevelopmentTaskClaim> {
        self.service
            .reserve_development_tasks(&self.session, &self.scope, self.graph().revision, 8)
            .unwrap()
    }
}
fn task(title: &str) -> DevelopmentTaskInput {
    DevelopmentTaskInput {
        id: Uuid::new_v4(),
        title: title.into(),
        instructions: "Implement and verify a bounded development change.".into(),
        parent_task_id: None,
        depends_on: vec![],
        provider: Provider::Codex,
        working_copy_id: "original".into(),
    }
}

#[test]
fn graph_survives_encrypted_store_reopen_and_same_command_is_idempotent() {
    let f = Fixture::new();
    let command = DevelopmentCommand {
        command_id: "add-tasks".into(),
        scope: f.scope.clone(),
        expected_revision: 0,
        operation: DevelopmentOperation::AddTasks {
            tasks: vec![task("Editor")],
        },
    };
    let first = f
        .service
        .update_development_graph(&f.session, &command)
        .unwrap();
    let original = f
        .service
        .store
        .authenticated_command_projection(&key(&f.scope), &command.command_id)
        .unwrap()
        .unwrap();
    let owner =
        codeswitch_storage::InventoryOwnership::project(f.scope.expected_project_id.to_string());
    assert_eq!(original.ownership, owner);
    let events = f
        .service
        .store
        .load_command_evidence(&key(&f.scope), &command.command_id)
        .unwrap()
        .unwrap()
        .events;
    assert!(!events.is_empty());
    for event in events {
        assert_eq!(
            f.service.store.event_ownership(event.sequence).unwrap(),
            Some(owner.clone())
        );
    }
    let again = f
        .service
        .update_development_graph(&f.session, &command)
        .unwrap();
    assert_eq!(first.revision, again.revision);
    assert_eq!(first.last_sequence, again.last_sequence);
    let other =
        CoordinatorService::new(Store::open(f.dir.path().join("store.db"), &[42; 32]).unwrap());
    let saved = other.development_graph(&f.session, &f.scope).unwrap();
    assert_eq!(saved.tasks[0].input.title, "Editor");
    assert!(!saved.execution_available);
    let mut changed = command;
    changed.operation = DevelopmentOperation::AppendContext {
        task_id: None,
        text: "Different request".into(),
    };
    assert!(f
        .service
        .update_development_graph(&f.session, &changed)
        .is_err());
}

#[test]
fn dependencies_lead_provenance_and_context_cursors_survive_progress() {
    let f = Fixture::new();
    let lead = task("Lead");
    let mut child = task("Worker");
    child.parent_task_id = Some(lead.id);
    child.depends_on.push(lead.id);
    f.add(vec![lead.clone(), child.clone()]);
    assert_eq!(
        f.service
            .development_ready_tasks(&f.session, &f.scope, 8)
            .unwrap()[0]
            .input
            .id,
        lead.id
    );
    let claims = f.reserve();
    assert_eq!(claims.len(), 1);
    f.service
        .report_development_task(
            &f.session,
            &claims[0],
            DevelopmentTaskReport::Progress {
                text: "Selected file ownership and integration order.".into(),
                observed_context_cursor: f.graph().last_sequence,
            },
        )
        .unwrap();
    let done = f
        .service
        .report_development_task(
            &f.session,
            &claims[0],
            DevelopmentTaskReport::Completed {
                summary: "Lead task complete.".into(),
            },
        )
        .unwrap();
    let last = done.context.last().unwrap();
    assert_eq!(
        last.provenance,
        DevelopmentProvenance::Task {
            task_id: lead.id,
            attempt_id: claims[0].attempt_id()
        }
    );
    assert_eq!(
        f.service
            .development_ready_tasks(&f.session, &f.scope, 8)
            .unwrap()[0]
            .input
            .id,
        child.id
    );
    let first = f
        .service
        .development_context(&f.session, &f.scope, 0, 2)
        .unwrap();
    assert!(first.has_more);
    let next = f
        .service
        .development_context(&f.session, &f.scope, first.next_cursor, 100)
        .unwrap();
    assert_eq!(next.next_cursor, done.last_sequence);
    assert!(!next.has_more);
    assert!(!next.truncated);
}

#[test]
fn duplicate_unknown_and_cyclic_dependencies_or_parent_links_are_rejected_atomically() {
    let f = Fixture::new();
    let mut one = task("One");
    let mut two = task("Two");
    one.depends_on.push(two.id);
    two.depends_on.push(one.id);
    assert!(f
        .update(DevelopmentOperation::AddTasks {
            tasks: vec![one.clone(), two.clone()]
        })
        .is_err());
    one.depends_on.clear();
    two.depends_on.clear();
    one.parent_task_id = Some(two.id);
    two.parent_task_id = Some(one.id);
    assert!(f
        .update(DevelopmentOperation::AddTasks {
            tasks: vec![one.clone(), two]
        })
        .is_err());
    one.parent_task_id = None;
    one.depends_on.push(Uuid::new_v4());
    assert!(f
        .update(DevelopmentOperation::AddTasks { tasks: vec![one] })
        .is_err());
    let duplicate = task("Duplicate");
    assert!(f
        .update(DevelopmentOperation::AddTasks {
            tasks: vec![duplicate.clone(), duplicate]
        })
        .is_err());
    assert_eq!(f.graph().revision, 0);
}

#[test]
fn stale_project_revision_and_unregistered_working_copies_cannot_enter_graph() {
    let f = Fixture::new();
    let mut bad_scope = f.scope.clone();
    bad_scope.expected_project_id = Uuid::new_v4();
    assert!(f.service.development_graph(&f.session, &bad_scope).is_err());
    bad_scope = f.scope.clone();
    bad_scope.expected_project_revision += 1;
    assert!(f.service.development_graph(&f.session, &bad_scope).is_err());
    let mut invalid_copy = task("Unknown copy");
    invalid_copy.working_copy_id = "/tmp/arbitrary".into();
    assert!(f
        .update(DevelopmentOperation::AddTasks {
            tasks: vec![invalid_copy]
        })
        .is_err());
    f.add(vec![task("Original")]);
    assert!(f
        .service
        .update_development_graph(
            &f.session,
            &DevelopmentCommand {
                command_id: Uuid::new_v4().to_string(),
                scope: f.scope.clone(),
                expected_revision: 0,
                operation: DevelopmentOperation::AppendContext {
                    task_id: None,
                    text: "Stale".into()
                }
            }
        )
        .is_err());
}

#[test]
fn same_copy_is_serialized_and_stop_requires_original_owner_to_settle() {
    let f = Fixture::new();
    let first = task("One");
    let second = task("Two");
    f.add(vec![first.clone(), second.clone()]);
    let claims = f.reserve();
    assert_eq!(claims.len(), 1);
    assert!(f.reserve().is_empty());
    let stopped = f
        .update(DevelopmentOperation::RequestStop { task_id: first.id })
        .unwrap();
    assert_eq!(
        stopped.tasks[0].status,
        DevelopmentTaskStatus::StopRequested
    );
    assert!(f
        .service
        .report_development_task(
            &f.session,
            &claims[0],
            DevelopmentTaskReport::Completed {
                summary: "Done".into()
            }
        )
        .is_err());
    f.service
        .report_development_task(
            &f.session,
            &claims[0],
            DevelopmentTaskReport::Stopped {
                summary: "Adapter observed stop.".into(),
            },
        )
        .unwrap();
    assert_eq!(f.reserve()[0].task_id(), second.id);
    assert!(f
        .service
        .report_development_task(
            &f.session,
            &claims[0],
            DevelopmentTaskReport::Stopped {
                summary: "Repeated observation.".into()
            }
        )
        .is_err());
}

#[test]
fn restart_fences_reservations_and_never_reissues_claims_or_releases_writers() {
    let f = Fixture::new();
    f.add(vec![task("One"), task("Two")]);
    let claim = f.reserve().pop().unwrap();
    let writer = f
        .service
        .reserve_direct_chat_writer(
            &f.session,
            f.scope.expected_project_id,
            f.scope.expected_project_revision,
            Uuid::new_v4(),
        )
        .unwrap();
    let fresh = f.service.begin_execution_lifecycle().unwrap();
    let recovered = f.service.development_graph(&fresh, &f.scope).unwrap();
    assert_eq!(
        recovered.tasks[0].status,
        DevelopmentTaskStatus::RecoveryRequired
    );
    assert!(f
        .service
        .development_ready_tasks(&fresh, &f.scope, 8)
        .unwrap()
        .is_empty());
    assert!(f
        .service
        .report_development_task(
            &fresh,
            &claim,
            DevelopmentTaskReport::Completed {
                summary: "Old worker".into()
            }
        )
        .is_err());
    let persisted = f
        .service
        .update_development_graph(
            &fresh,
            &DevelopmentCommand {
                command_id: "recover".into(),
                scope: f.scope.clone(),
                expected_revision: recovered.revision,
                operation: DevelopmentOperation::RecoverInterrupted,
            },
        )
        .unwrap();
    assert_eq!(
        persisted.tasks[0].status,
        DevelopmentTaskStatus::RecoveryRequired
    );
    assert!(f
        .service
        .finish_direct_chat_writer(&fresh, &writer, true)
        .is_err());
    assert!(f
        .service
        .reserve_direct_chat_writer(
            &fresh,
            f.scope.expected_project_id,
            f.scope.expected_project_revision,
            Uuid::new_v4()
        )
        .is_err());
}

#[test]
fn scheduling_completion_does_not_admit_or_release_physical_writers() {
    let f = Fixture::new();
    f.add(vec![task("One")]);
    let writer = f
        .service
        .reserve_direct_chat_writer(
            &f.session,
            f.scope.expected_project_id,
            f.scope.expected_project_revision,
            Uuid::new_v4(),
        )
        .unwrap();
    // This is a bookkeeping reservation despite the occupied physical workspace.
    let claim = f.reserve().pop().unwrap();
    f.service
        .report_development_task(
            &f.session,
            &claim,
            DevelopmentTaskReport::Completed {
                summary: "Scheduling test only, no provider was invoked.".into(),
            },
        )
        .unwrap();
    assert!(f
        .service
        .reserve_direct_chat_writer(
            &f.session,
            f.scope.expected_project_id,
            f.scope.expected_project_revision,
            Uuid::new_v4()
        )
        .is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
    assert!(f
        .service
        .reserve_direct_chat_writer(
            &f.session,
            f.scope.expected_project_id,
            f.scope.expected_project_revision,
            Uuid::new_v4()
        )
        .is_ok());
}

#[test]
fn unknown_outcome_remains_fenced_and_bad_context_cursor_is_rejected() {
    let f = Fixture::new();
    f.add(vec![task("One"), task("Two")]);
    let claim = f.reserve().pop().unwrap();
    assert!(f
        .service
        .report_development_task(
            &f.session,
            &claim,
            DevelopmentTaskReport::Progress {
                text: "Stale context".into(),
                observed_context_cursor: u64::MAX
            }
        )
        .is_err());
    let unknown = f
        .service
        .report_development_task(
            &f.session,
            &claim,
            DevelopmentTaskReport::OutcomeUnknown {
                reason: "Process observation was interrupted.".into(),
            },
        )
        .unwrap();
    assert_eq!(
        unknown.tasks[0].status,
        DevelopmentTaskStatus::RecoveryRequired
    );
    assert!(f.reserve().is_empty());
    assert!(f
        .service
        .report_development_task(
            &f.session,
            &claim,
            DevelopmentTaskReport::Completed {
                summary: "Pretend retry".into()
            }
        )
        .is_err());
    assert!(f
        .service
        .development_context(&f.session, &f.scope, u64::MAX, 10)
        .is_err());
}

#[test]
fn malformed_batch_bounds_and_unknown_task_context_are_rejected() {
    let f = Fixture::new();
    assert!(f
        .service
        .development_ready_tasks(&f.session, &f.scope, 0)
        .is_err());
    assert!(f
        .service
        .development_ready_tasks(&f.session, &f.scope, 9)
        .is_err());
    assert!(f
        .service
        .development_context(&f.session, &f.scope, 0, 101)
        .is_err());
    assert!(f
        .update(DevelopmentOperation::AddTasks {
            tasks: (0..65).map(|_| task("Many")).collect()
        })
        .is_err());
    assert!(f
        .update(DevelopmentOperation::AppendContext {
            task_id: Some(Uuid::new_v4()),
            text: "Wrong task".into()
        })
        .is_err());
    assert!(f
        .update(DevelopmentOperation::AppendContext {
            task_id: None,
            text: "x".repeat(4001)
        })
        .is_err());
    assert!(f.graph().tasks.is_empty());
}

#[test]
fn recent_context_reports_truncation_without_resetting_sequence() {
    let f = Fixture::new();
    let mut record = load(&f.service, &f.scope).unwrap();
    for index in 0..MAX_CONTEXT + 3 {
        append(
            &mut record.graph,
            None,
            DevelopmentProvenance::User,
            &format!("Update {index}"),
        )
        .unwrap();
    }
    commit(
        &f.service,
        &f.session,
        &f.scope,
        record,
        "bounded-history",
        0,
    )
    .unwrap();
    let page = f
        .service
        .development_context(&f.session, &f.scope, 0, 100)
        .unwrap();
    assert!(page.truncated);
    assert_eq!(page.entries[0].sequence, 4);
    assert_eq!(page.latest_cursor, (MAX_CONTEXT + 3) as u64);
    assert_eq!(page.entries.len(), 100);
    assert!(page.has_more);
}

#[test]
fn concurrent_updates_have_one_durable_winner() {
    let f = Fixture::new();
    f.add(vec![task("One")]);
    let revision = f.graph().revision;
    let barrier = std::sync::Barrier::new(2);
    let outcomes = std::thread::scope(|threads| {
        let handles: Vec<_> = (0..2)
            .map(|index| {
                let f = &f;
                let barrier = &barrier;
                threads.spawn(move || {
                    barrier.wait();
                    f.service
                        .update_development_graph(
                            &f.session,
                            &DevelopmentCommand {
                                command_id: format!("concurrent-{index}"),
                                scope: f.scope.clone(),
                                expected_revision: revision,
                                operation: DevelopmentOperation::AppendContext {
                                    task_id: None,
                                    text: format!("Update {index}"),
                                },
                            },
                        )
                        .is_ok()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(outcomes.iter().filter(|outcome| **outcome).count(), 1);
    assert_eq!(f.graph().revision, revision + 1);
    assert_eq!(f.graph().context.len(), 2);
}

#[test]
fn linked_copy_bindings_support_bounded_scheduling_without_bypassing_shared_git_lease() {
    let f = Fixture::new();
    let root = f.dir.path().join("project");
    let repository = git2::Repository::init(&root).unwrap();
    let tree_id = repository.index().unwrap().write_tree().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Initial fixture",
            &tree,
            &[],
        )
        .unwrap();
    let linked = f.dir.path().join("linked");
    let output = std::process::Command::new("/usr/bin/git")
        .args(["worktree", "add", "--detach"])
        .arg(&linked)
        .arg("HEAD")
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let git = f
        .service
        .source_control_status(
            &f.session,
            &ScmScope {
                expected_project_id: f.scope.expected_project_id,
                expected_project_revision: f.scope.expected_project_revision,
                repository_id: "original".into(),
            },
        )
        .unwrap();
    let copy = git
        .git
        .working_copies
        .iter()
        .find(|copy| copy.kind == "worktree")
        .unwrap();
    let one = task("Original");
    let mut two = task("Linked");
    two.working_copy_id = copy.id.clone();
    f.add(vec![one, two]);
    assert_eq!(
        f.service
            .development_ready_tasks(&f.session, &f.scope, 1)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        f.service
            .development_ready_tasks(&f.session, &f.scope, 2)
            .unwrap()
            .len(),
        2
    );
    let claims = f.reserve();
    assert_eq!(claims.len(), 2);
    let writer = f
        .service
        .reserve_direct_chat_writer(
            &f.session,
            f.scope.expected_project_id,
            f.scope.expected_project_revision,
            Uuid::new_v4(),
        )
        .unwrap();
    let status = f
        .service
        .source_control_status(
            &f.session,
            &ScmScope {
                expected_project_id: f.scope.expected_project_id,
                expected_project_revision: f.scope.expected_project_revision,
                repository_id: copy.id.clone(),
            },
        )
        .unwrap();
    assert!(!status.writable);
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
}

#[test]
fn original_native_claim_reports_to_its_project_after_visible_project_changes() {
    use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
    let f = Fixture::new();
    f.add(vec![task("Original project work")]);
    let claim = f.reserve().pop().unwrap();
    let other_root = f.dir.path().join("other-project");
    std::fs::create_dir(&other_root).unwrap();
    let catalog = f.service.project_catalog(&f.session).unwrap();
    let selected = f
        .service
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: Some(f.scope.expected_project_id),
                expected_project_revision: f.scope.expected_project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: "Other".into(),
                    root_path: other_root.to_string_lossy().into_owned(),
                },
            },
        )
        .unwrap();
    assert_ne!(selected.project_id, f.scope.expected_project_id);
    assert!(f.service.development_graph(&f.session, &f.scope).is_err());
    let context = f
        .service
        .development_task_context(&f.session, &claim, 0, 100)
        .unwrap();
    assert_eq!(context.entries.len(), 2);
    let completed = f
        .service
        .report_development_task(
            &f.session,
            &claim,
            DevelopmentTaskReport::Completed {
                summary: "Original project completed after navigation.".into(),
            },
        )
        .unwrap();
    assert_eq!(
        completed.scope.expected_project_id,
        f.scope.expected_project_id
    );
    assert_eq!(completed.tasks[0].status, DevelopmentTaskStatus::Completed);
    let other_scope = DevelopmentScope {
        expected_project_id: selected.project_id,
        expected_project_revision: selected.project_revision,
    };
    assert!(f
        .service
        .development_graph(&f.session, &other_scope)
        .unwrap()
        .tasks
        .is_empty());
    assert_eq!(
        f.service.snapshot().unwrap().project.unwrap().id,
        selected.project_id.to_string()
    );
}
