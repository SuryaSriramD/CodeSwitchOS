use super::*;
#[path = "direct_chat_reservation_census_tests.rs"]
mod reservation_census_tests;
use crate::source_control::{ScmOperationRequest, ScmScope};
use crate::{Actor, Command, Operation};
use codeswitch_workspace::source_control::ScmAction;
use std::sync::Arc;

#[test]
fn human_terminals_share_editor_writes_but_exclude_agents_and_unknown_owners() {
    let f = Fixture::new(false);
    let terminal = f
        .service
        .reserve_human_workspace_writer(&f.session, f.project, f.revision, Uuid::new_v4())
        .unwrap();
    let other = f
        .service
        .reserve_human_workspace_writer(&f.session, f.project, f.revision, Uuid::new_v4())
        .unwrap();
    f.service
        .with_project_file_write(&f.session, f.project, f.revision, |root| {
            std::fs::write(root.join("shared.txt"), "saved").map_err(persistence)
        })
        .unwrap();
    assert!(f.reserve().is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &terminal, true)
        .unwrap();
    assert!(f.reserve().is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &other, false)
        .unwrap();
    assert!(f
        .service
        .with_project_file_write(&f.session, f.project, f.revision, |_| Ok(()))
        .is_err());
}

#[test]
fn bound_human_copy_writes_keep_generation_and_agent_exclusion() {
    let f = Fixture::new(false);
    assert!(f.service.storage_retention_is_quiescent().unwrap());
    let binding = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap()
        .binding;
    let terminal = f
        .service
        .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
        .unwrap();
    f.service
        .with_working_copy_file_write(&f.session, &binding, |root| {
            std::fs::write(root.join("bound.txt"), "kept").map_err(persistence)
        })
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(f.root.join("bound.txt")).unwrap(),
        "kept"
    );
    assert!(f.reserve().is_err());
    assert!(!f.service.storage_retention_is_quiescent().unwrap());
    let mut stale = binding.clone();
    stale.root_generation = "replaced-root".into();
    assert!(f
        .service
        .with_working_copy_file_write(&f.session, &stale, |_| Ok(()))
        .is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &terminal, true)
        .unwrap();
    assert!(f.service.storage_retention_is_quiescent().unwrap());
    let agent = f.reserve().unwrap();
    assert!(f
        .service
        .with_working_copy_file_write(&f.session, &binding, |_| Ok(()))
        .is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &agent, false)
        .unwrap();
    assert!(f
        .service
        .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
        .is_err());
    assert!(!f.service.storage_retention_is_quiescent().unwrap());
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    project: Uuid,
    revision: u64,
}
impl Fixture {
    fn new(git: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        if git {
            git2::Repository::init(&root).unwrap();
        }
        std::fs::write(root.join("sample.txt"), "local sample\n").unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(dir.path().join("store.db"), &[42; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let snapshot = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Chat project".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        Self {
            _dir: dir,
            root,
            service,
            session,
            project: snapshot.project.unwrap().id.parse().unwrap(),
            revision: snapshot.revision,
        }
    }
    fn reserve(&self) -> Result<DirectChatWriter> {
        self.service.reserve_direct_chat_writer(
            &self.session,
            self.project,
            self.revision,
            Uuid::new_v4(),
        )
    }
    fn scope(&self) -> ScmScope {
        ScmScope {
            expected_project_id: self.project,
            expected_project_revision: self.revision,
            repository_id: "original".into(),
        }
    }
}
#[test]
fn settled_chat_releases_git_but_active_chat_blocks_git_and_other_chats() {
    let f = Fixture::new(true);
    let writer = f.reserve().unwrap();
    writer.verify().unwrap();
    assert!(f.reserve().is_err());
    let status = f
        .service
        .source_control_status(&f.session, &f.scope())
        .unwrap();
    assert!(!status.writable);
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
    assert!(
        f.service
            .source_control_status(&f.session, &f.scope())
            .unwrap()
            .writable
    );
    let next = f.reserve().unwrap();
    assert!(next.generation > writer.generation);
}
#[test]
fn reserved_git_blocks_chat_until_original_git_owner_finishes() {
    let f = Fixture::new(true);
    let status = f
        .service
        .source_control_status(&f.session, &f.scope())
        .unwrap();
    let request = ScmOperationRequest {
        scope: ScmScope {
            repository_id: status.repository_id,
            ..f.scope()
        },
        request_id: Uuid::new_v4(),
        state_token: status.git.state_token,
        action: ScmAction::Stage {
            paths: vec!["sample.txt".into()],
        },
    };
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    assert!(f.reserve().is_err());
    f.service
        .run_source_control_operation(&f.session, prepared.work.unwrap())
        .unwrap();
    assert!(f.reserve().is_ok());
}
#[test]
fn unknown_chat_never_releases_on_retry_or_reconstructs_owner() {
    let f = Fixture::new(false);
    let writer = f.reserve().unwrap();
    f.service
        .finish_direct_chat_writer(&f.session, &writer, false)
        .unwrap();
    assert!(f
        .service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .is_err());
    assert!(f
        .service
        .reserve_direct_chat_writer(&f.session, f.project, f.revision, writer.run_id)
        .is_err());
    assert!(f.reserve().is_err());
}
#[test]
fn restart_fences_chat_and_preserves_encrypted_journal() {
    let f = Fixture::new(false);
    let writer = f.reserve().unwrap();
    let journal = serde_json::json!({"messages":[{"role":"user","text":"Keep this conversation"}]});
    assert_eq!(
        f.service
            .save_direct_chat_journal(&f.session, 0, &journal)
            .unwrap(),
        1
    );
    let fresh = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .finish_direct_chat_writer(&fresh, &writer, true)
        .is_err());
    assert!(f
        .service
        .reserve_direct_chat_writer(&fresh, f.project, f.revision, Uuid::new_v4())
        .is_err());
    assert_eq!(
        f.service.read_direct_chat_journal(&fresh).unwrap(),
        Some((1, journal))
    );
    assert!(f.service.read_direct_chat_journal(&f.session).is_err());
}
#[test]
fn stale_project_and_stale_journal_writes_cannot_cross_scope() {
    let f = Fixture::new(false);
    assert!(f
        .service
        .reserve_direct_chat_writer(&f.session, Uuid::new_v4(), f.revision, Uuid::new_v4())
        .is_err());
    assert!(f
        .service
        .reserve_direct_chat_writer(&f.session, f.project, f.revision + 1, Uuid::new_v4())
        .is_err());
    let value = serde_json::json!({"conversation":"one"});
    assert_eq!(
        f.service
            .save_direct_chat_journal(&f.session, 0, &value)
            .unwrap(),
        1
    );
    assert!(f
        .service
        .save_direct_chat_journal(&f.session, 0, &serde_json::json!({"conversation":"stale"}))
        .is_err());
    assert_eq!(
        f.service.read_direct_chat_journal(&f.session).unwrap(),
        Some((1, value))
    );
}
#[test]
fn competing_native_conversations_get_only_one_writer() {
    let f = Fixture::new(false);
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let threads = (0..2)
        .map(|_| {
            let service = f.service.clone();
            let session = f.session.clone();
            let barrier = barrier.clone();
            let project = f.project;
            let revision = f.revision;
            std::thread::spawn(move || {
                barrier.wait();
                service.reserve_direct_chat_writer(&session, project, revision, Uuid::new_v4())
            })
        })
        .collect::<Vec<_>>();
    let results = threads
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
}
#[test]
fn replaced_project_root_invalidates_original_token() {
    let f = Fixture::new(false);
    let writer = f.reserve().unwrap();
    std::fs::rename(&f.root, f.root.with_extension("moved")).unwrap();
    std::fs::create_dir(&f.root).unwrap();
    assert!(writer.verify().is_err());
    assert!(f
        .service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .is_err());
    assert!(f.reserve().is_err());
}
#[test]
fn old_snapshot_serialization_omits_empty_direct_chat_records() {
    let value = serde_json::to_value(ExecutionSnapshot::default()).unwrap();
    assert!(value.get("directChatRuns").is_none());
    let restored: ExecutionSnapshot = serde_json::from_value(value).unwrap();
    assert!(restored.direct_chat_runs.is_empty());
}

#[test]
fn linked_worktree_created_after_chat_reservation_cannot_gain_a_writer() {
    let f = Fixture::new(true);
    let repo = git2::Repository::open(&f.root).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("sample.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "Fixture", &tree, &[])
        .unwrap();
    let writer = f.reserve().unwrap();
    let linked = f._dir.path().join("linked");
    repo.worktree("linked", &linked, None).unwrap();
    let state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let linked_scope = PhysicalScope::observe(&linked).unwrap();
    assert!(scm::check_git_alias(&state, &linked_scope).is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
    let state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert!(scm::check_git_alias(&state, &linked_scope).is_ok());
}

#[test]
fn snapshot_reconciles_atomic_admission_and_finish_between_observer_reads() {
    let f = Fixture::new(false);
    let authority = ExecutionAuthority::new(&f.service.store);
    let mut writer = None;
    let admitted = authority
        .snapshot_observing(|| {
            if writer.is_none() {
                writer = Some(f.reserve().unwrap());
            }
        })
        .unwrap();
    let writer = writer.unwrap();
    assert!(!admitted.direct_chat_runs[&writer.run_id].finished);
    let mut finished = false;
    let settled = authority
        .snapshot_observing(|| {
            if !finished {
                f.service
                    .finish_direct_chat_writer(&f.session, &writer, true)
                    .unwrap();
                finished = true;
            }
        })
        .unwrap();
    assert!(settled.direct_chat_runs[&writer.run_id].finished);
}

#[test]
fn snapshot_retries_are_bounded_when_execution_keeps_changing() {
    let f = Fixture::new(false);
    let mut reads = 0;
    let result = ExecutionAuthority::new(&f.service.store).snapshot_observing(|| {
        let writer = f.reserve().unwrap();
        f.service
            .finish_direct_chat_writer(&f.session, &writer, true)
            .unwrap();
        reads += 1;
    });
    assert_eq!(reads, 4);
    assert!(matches!(result, Err(Error::StaleRevision { .. })));
}

#[test]
fn stable_companion_tampering_is_still_rejected_without_retry() {
    let f = Fixture::new(false);
    let writer = f.reserve().unwrap();
    let previous = load(&f.service.store, writer.run_id).unwrap().unwrap();
    let mut forged = previous.run.clone();
    forged.finished = true;
    let record = Record {
        revision: previous.revision + 1,
        run: forged,
    };
    f.service
        .store
        .commit(
            &key(writer.run_id),
            previous.revision,
            &Uuid::new_v4().to_string(),
            &serde_json::to_value(record).unwrap(),
            &[],
        )
        .unwrap();
    let mut reads = 0;
    assert!(ExecutionAuthority::new(&f.service.store)
        .snapshot_observing(|| reads += 1)
        .is_err());
    assert_eq!(reads, 1);
}

#[path = "direct_chat_inventory_tests.rs"]
mod inventory_tests;

#[path = "direct_chat_reservation_paging_tests.rs"]
mod reservation_paging_tests;

#[path = "direct_chat_human_group_tests.rs"]
mod human_group_tests;

#[path = "direct_chat_project_lifecycle_tests.rs"]
mod project_lifecycle_tests;
