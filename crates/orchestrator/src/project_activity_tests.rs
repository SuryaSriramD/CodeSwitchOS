use super::*;
use crate::{Actor, Command, Operation};
use codeswitch_storage::Store;

struct Fixture {
    _dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    project: Uuid,
    revision: u64,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[72; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Context fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        Self {
            _dir: dir,
            service,
            session,
            project: state.project.unwrap().id.parse().unwrap(),
            revision: state.revision,
        }
    }
    fn run(&self, conversation: &str) -> (DirectChatWriter, ProjectRunHandle) {
        let writer = self
            .service
            .reserve_direct_chat_writer(&self.session, self.project, self.revision, Uuid::new_v4())
            .unwrap();
        let run = self
            .service
            .register_project_run(
                &self.session,
                &writer,
                ProjectRunInput {
                    conversation_id: conversation.into(),
                    task_id: None,
                    parent_run_id: None,
                    provider: Provider::Codex,
                    objective: "Implement the requested change".into(),
                    depends_on: vec![],
                    parallel_enabled: false,
                },
            )
            .unwrap();
        (writer, run)
    }
}
fn progress(kind: ActivityKind, text: &str) -> ActivityUpdate {
    ActivityUpdate {
        kind,
        text: text.into(),
        affected_paths: vec![],
        evidence_refs: vec![],
    }
}

#[test]
fn independent_conversations_receive_peer_decisions_with_spawning_disabled() {
    let f = Fixture::new();
    let (writer, one) = f.run("one");
    assert!(f.service.try_start_project_run(&f.session, &one).unwrap());
    f.service
        .publish_project_activity(
            &f.session,
            &one,
            progress(
                ActivityKind::Decision,
                "Use the existing parser; do not replace it",
            ),
        )
        .unwrap();
    f.service
        .finish_project_run(
            &f.session,
            &one,
            RunOutcome::Completed,
            "Parser change ready for review",
        )
        .unwrap();
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
    let (_, two) = f.run("independent-two");
    assert!(f.service.try_start_project_run(&f.session, &two).unwrap());
    let brief = f
        .service
        .prepare_project_brief(&f.session, &two, "turn-two")
        .unwrap();
    assert!(brief.text.contains("Use the existing parser"));
    assert!(brief.text.contains("conversation one"));
    let view = f.service.project_activity(&f.session, f.project).unwrap();
    let run = view.runs.iter().find(|r| r.run_id == two.run_id).unwrap();
    assert!(!run.parallel_enabled);
    assert_eq!(run.delivered_through_sequence, 0);
    assert_eq!(run.delivery.as_ref().unwrap().state, DeliveryState::Pending);
    f.service
        .confirm_project_delivery(&f.session, &two, brief.manifest_id, false)
        .unwrap();
    let view = f.service.project_activity(&f.session, f.project).unwrap();
    let run = view.runs.iter().find(|r| r.run_id == two.run_id).unwrap();
    assert!(run.delivered_through_sequence > 0);
    assert_eq!(run.acknowledged_through_sequence, 0);
    f.service
        .confirm_project_delivery(&f.session, &two, brief.manifest_id, true)
        .unwrap();
    assert_eq!(
        f.service
            .project_activity(&f.session, f.project)
            .unwrap()
            .runs
            .iter()
            .find(|r| r.run_id == two.run_id)
            .unwrap()
            .delivery
            .as_ref()
            .unwrap()
            .state,
        DeliveryState::ProviderAcknowledged
    );
}

#[test]
fn forged_reordered_and_duplicate_receipts_cannot_advance_another_recipient() {
    let f = Fixture::new();
    let (_, run) = f.run("one");
    f.service.try_start_project_run(&f.session, &run).unwrap();
    let first = f
        .service
        .prepare_project_brief(&f.session, &run, "first")
        .unwrap();
    assert!(f
        .service
        .confirm_project_delivery(&f.session, &run, Uuid::new_v4(), true)
        .is_err());
    assert!(f
        .service
        .prepare_project_brief(&f.session, &run, "another")
        .is_err());
    f.service
        .confirm_project_delivery(&f.session, &run, first.manifest_id, false)
        .unwrap();
    f.service
        .publish_project_activity(
            &f.session,
            &run,
            progress(
                ActivityKind::Intention,
                "I plan to run tests (not a check result)",
            ),
        )
        .unwrap();
    let second = f
        .service
        .prepare_project_brief(&f.session, &run, "second")
        .unwrap();
    assert!(f
        .service
        .confirm_project_delivery(&f.session, &run, first.manifest_id, true)
        .is_err());
    f.service
        .confirm_project_delivery(&f.session, &run, second.manifest_id, true)
        .unwrap();
    f.service
        .confirm_project_delivery(&f.session, &run, second.manifest_id, true)
        .unwrap();
    f.service
        .confirm_project_delivery(&f.session, &run, second.manifest_id, false)
        .unwrap();
    assert_eq!(
        f.service
            .project_activity(&f.session, f.project)
            .unwrap()
            .runs[0]
            .delivery
            .as_ref()
            .unwrap()
            .state,
        DeliveryState::ProviderAcknowledged
    );
}

#[test]
fn delayed_reader_gets_checkpoint_and_recent_updates_beyond_512() {
    let f = Fixture::new();
    let (_, run) = f.run("delayed");
    f.service.try_start_project_run(&f.session, &run).unwrap();
    // One atomic burst models transport batching without 530 fsyncs in this test.
    mutate(&f.service, &f.session, |state| {
        append(
            state,
            f.project,
            Some(run.run_id),
            progress(
                ActivityKind::Decision,
                "Preserve the original branch and index",
            ),
        )?;
        for i in 0..530 {
            append(
                state,
                f.project,
                Some(run.run_id),
                progress(ActivityKind::Progress, &format!("Observed command {i}")),
            )?;
        }
        Ok(())
    })
    .unwrap();
    let view = f.service.project_activity(&f.session, f.project).unwrap();
    assert_eq!(view.events.len(), 512);
    assert!(view.checkpoint.through_sequence > 0);
    let brief = f
        .service
        .prepare_project_brief(&f.session, &run, "wake")
        .unwrap();
    assert!(brief
        .text
        .contains("Preserve the original branch and index"));
    assert!(brief.text.contains("Observed command 529"));
    assert_eq!(view.runs[0].delivered_through_sequence, 0);
    f.service
        .confirm_project_delivery(&f.session, &run, brief.manifest_id, true)
        .unwrap();
    assert_eq!(
        f.service
            .project_activity(&f.session, f.project)
            .unwrap()
            .runs[0]
            .acknowledged_through_sequence,
        view.latest_sequence
    );
}

#[test]
fn restart_fences_original_handle_and_never_replays_uncertain_process() {
    let f = Fixture::new();
    let (_, run) = f.run("one");
    f.service.try_start_project_run(&f.session, &run).unwrap();
    let restarted = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .finish_project_run(&restarted, &run, RunOutcome::Completed, "cannot report")
        .is_err());
    let view = f.service.project_activity(&restarted, f.project).unwrap();
    assert_eq!(view.runs[0].phase, RunPhase::RecoveryRequired);
    assert!(f
        .service
        .project_activity(&restarted, Uuid::new_v4())
        .is_err());
}

#[test]
fn scheduler_is_fair_dependency_only_and_has_no_reserved_parent_slot() {
    let f = Fixture::new();
    let (_, run) = f.run("one");
    let mut state = load(&f.service).unwrap();
    state.limit = 1;
    let original = state.runs[&run.run_id].clone();
    state.runs.clear();
    let p1 = Uuid::from_u128(1);
    let p2 = Uuid::from_u128(2);
    let mut add = |id, project, order, parent, deps| {
        let mut r = original.clone();
        r.run_id = Uuid::from_u128(id);
        r.project_id = project;
        r.created_order = order;
        r.parent_run_id = parent;
        r.depends_on = deps;
        state.runs.insert(r.run_id, r);
    };
    add(11, p1, 1, None, vec![]);
    add(12, p1, 2, Some(Uuid::from_u128(11)), vec![]);
    add(21, p2, 3, None, vec![]);
    add(22, p2, 4, None, vec![Uuid::from_u128(21)]);
    assert_eq!(next_ready(&state), Some(Uuid::from_u128(11)));
    state.runs.get_mut(&Uuid::from_u128(11)).unwrap().phase = RunPhase::Completed;
    state.last_project = Some(p1);
    assert_eq!(next_ready(&state), Some(Uuid::from_u128(21)));
    state.runs.get_mut(&Uuid::from_u128(21)).unwrap().phase = RunPhase::Running;
    assert_eq!(next_ready(&state), None);
    state.limit = 3;
    assert_eq!(next_ready(&state), Some(Uuid::from_u128(12)));
}

#[test]
fn concurrent_conversations_use_frozen_independent_repositories_and_share_briefs() {
    let mut f = Fixture::new();
    let root = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap()
        .root;
    let repo = git2::Repository::init(&root).unwrap();
    std::fs::write(root.join("code.txt"), "baseline\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("code.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "fixture",
        &repo.find_tree(tree_id).unwrap(),
        &[],
    )
    .unwrap();
    let (_, first) = f.run("original");
    f.service.try_start_project_run(&f.session, &first).unwrap();
    std::fs::write(root.join("code.txt"), "first agent is editing\n").unwrap();
    let peer = f
        .service
        .create_peer_working_copy(&f.session, f.project, &f._dir.path().join("managed"))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(peer.root.join("code.txt")).unwrap(),
        "baseline\n"
    );
    let peer_repo = git2::Repository::open(&peer.root).unwrap();
    assert_ne!(repo.path(), peer_repo.path());
    let writer = f
        .service
        .reserve_working_copy_writer(&f.session, &peer.binding, Uuid::new_v4())
        .unwrap();
    let second = f
        .service
        .register_project_run(
            &f.session,
            &writer,
            ProjectRunInput {
                conversation_id: "independent-peer".into(),
                task_id: None,
                parent_run_id: None,
                provider: Provider::Codex,
                objective: "Add tests".into(),
                depends_on: vec![],
                parallel_enabled: false,
            },
        )
        .unwrap();
    assert!(f
        .service
        .try_start_project_run(&f.session, &second)
        .unwrap());
    f.service
        .publish_project_activity(
            &f.session,
            &first,
            ActivityUpdate {
                kind: ActivityKind::FilesChanged,
                text: "Observed code.txt changed".into(),
                affected_paths: vec!["code.txt".into()],
                evidence_refs: vec![],
            },
        )
        .unwrap();
    let brief = f
        .service
        .prepare_project_brief(&f.session, &second, "peer-turn")
        .unwrap();
    assert!(brief.text.contains("Observed code.txt changed"));
    assert_eq!(
        std::fs::read_to_string(root.join("code.txt")).unwrap(),
        "first agent is editing\n"
    );
    assert_ne!(writer.working_copy.working_copy_id, "original");
    // Restoring the same encrypted catalog in another store cannot regain
    // authority over old copies even if their original paths still exist.
    let restored_root = f._dir.path().join("restored-workspaces");
    std::fs::create_dir(&restored_root).unwrap();
    f.service.managed_workspace_root = Some(restored_root.canonicalize().unwrap());
    assert!(peer.root.exists());
    assert!(f
        .service
        .resolve_working_copy(&f.session, f.project, &peer.binding.working_copy_id)
        .is_err());
    assert!(f
        .service
        .reserve_human_working_copy_writer(&f.session, &peer.binding, Uuid::new_v4())
        .is_err());
    assert!(f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .is_ok());
}

#[test]
fn compacted_evidence_and_decision_receipts_remain_durable() {
    let f = Fixture::new();
    let id = Uuid::new_v4().to_string();
    let first = f
        .service
        .publish_project_decision_once(&f.session, f.project, &id, "Keep tests hermetic")
        .unwrap();
    assert_eq!(
        f.service
            .publish_project_decision_once(&f.session, f.project, &id, "Keep tests hermetic")
            .unwrap(),
        first
    );
    assert!(f
        .service
        .publish_project_decision_once(&f.session, f.project, &id, "Change intent")
        .is_err());
    mutate(&f.service, &f.session, |state| {
        for _ in 0..520 {
            append(
                state,
                f.project,
                None,
                progress(ActivityKind::Progress, "Saved observation"),
            )?;
        }
        Ok(())
    })
    .unwrap();
    let mut cursor = 0;
    let mut count = 0;
    loop {
        let page = f
            .service
            .read_project_activity_evidence(&f.session, f.project, cursor, 100)
            .unwrap();
        count += page.entries.len();
        cursor = page.next_storage_cursor;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(count, 521);
    assert_eq!(
        f.service
            .publish_project_decision_once(&f.session, f.project, &id, "Keep tests hermetic")
            .unwrap(),
        first
    );
}
