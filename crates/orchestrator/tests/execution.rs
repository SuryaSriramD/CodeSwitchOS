use codeswitch_orchestrator::{execution::*, Error};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::Store;
use std::{
    path::Path,
    sync::{Arc, Barrier},
};
use uuid::Uuid;

const KEY: [u8; 32] = [73; 32];

fn bindings() -> RunBindings {
    RunBindings {
        assignment_id: Uuid::new_v4(),
        assignment_generation: 1,
        connection: ConnectionBinding {
            id: Uuid::new_v4(),
            generation: 3,
            provider: ProviderKind::Codex,
            account_fingerprint: "a".repeat(64),
            runtime_version: "fixture-runtime-1".into(),
            configuration_digest: "b".repeat(64),
        },
        supervisor: Some(SupervisorBinding {
            team_id: Uuid::new_v4(),
            generation: 7,
            approved_plan_revision: 2,
        }),
        policy_revision: 4,
        runner_instance: Uuid::new_v4(),
    }
}

fn command(revision: u64, operation: ExecutionOperation) -> ExecutionCommand {
    ExecutionCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: revision,
        operation,
    }
}

fn reserve(revision: u64, root: &Path) -> ExecutionCommand {
    command(
        revision,
        ExecutionOperation::ReserveWriter {
            run_id: Uuid::new_v4(),
            root: root.into(),
            bindings: bindings(),
        },
    )
}

fn run_id(command: &ExecutionCommand) -> Uuid {
    match command.operation {
        ExecutionOperation::ReserveWriter { run_id, .. } => run_id,
        _ => panic!("not a reservation"),
    }
}

fn apply(
    authority: &ExecutionAuthority<'_>,
    session: &CoreSession,
    operation: ExecutionOperation,
) -> ExecutionSnapshot {
    authority
        .execute(
            session,
            &command(authority.snapshot().unwrap().revision, operation),
        )
        .unwrap()
        .snapshot
}

fn target(run: &ExecutionRun, action_id: Uuid) -> ActionTarget {
    ActionTarget {
        run_id: run.id,
        writer_generation: run.lease.generation,
        runner_instance: run.bindings.runner_instance,
        action_id,
        dispatch_id: run.actions[&action_id].dispatch_id,
    }
}

fn release(session: &CoreSession, run: &ExecutionRun, root: &Path) -> ReconciliationProof {
    ReconciliationProof::observed(
        session,
        run.id,
        run.lease.generation,
        run.bindings.runner_instance,
        root,
        Uuid::new_v4(),
        Uuid::new_v4(),
    )
    .unwrap()
}

#[test]
fn reopen_fences_sessions_preserves_bindings_and_keeps_unknown_writer_reserved() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let database = directory.path().join("authority.db");
    let store = Store::open(&database, &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot_command = Uuid::new_v4().to_string();
    let first = authority.begin_core(&boot_command, 0).unwrap();
    let reservation = reserve(1, &root);
    let id = run_id(&reservation);
    let initial = authority
        .execute(&first.session, &reservation)
        .unwrap()
        .snapshot;
    let generation = initial.runs[&id].lease.generation;
    let action_id = Uuid::new_v4();
    apply(
        &authority,
        &first.session,
        ExecutionOperation::PrepareAction {
            run_id: id,
            writer_generation: generation,
            action_id,
            kind: ActionKind::ModelAttempt,
        },
    );
    let dispatched = apply(
        &authority,
        &first.session,
        ExecutionOperation::MarkDispatched {
            run_id: id,
            writer_generation: generation,
            action_id,
            dispatch_id: Uuid::new_v4(),
        },
    );
    let old_proof = ActionResultProof::observed(
        &first.session,
        target(&dispatched.runs[&id], action_id),
        ObservedOutcome::Succeeded,
        Uuid::new_v4(),
    );
    drop(store);

    let store = Store::open(&database, &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    assert_eq!(authority.snapshot().unwrap(), dispatched);
    let second = authority
        .begin_core(&Uuid::new_v4().to_string(), dispatched.revision)
        .unwrap();
    let recovered = &second.receipt.snapshot;
    assert_eq!(recovered.runs[&id].bindings, initial.runs[&id].bindings);
    assert_eq!(recovered.runs[&id].lease.generation, generation);
    assert_eq!(
        recovered.runs[&id].lease.state,
        LeaseState::ReconciliationRequired
    );
    assert_eq!(
        recovered.runs[&id].actions[&action_id].state,
        ExecutionActionState::Unknown
    );
    assert!(matches!(
        authority.begin_core(&boot_command, 0),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        authority.execute(&first.session, &reservation),
        Err(Error::Permission(_))
    ));
    assert!(authority
        .execute(&second.session, &reserve(recovered.revision, &root))
        .is_err());
    assert!(authority
        .execute(
            &second.session,
            &command(
                recovered.revision,
                ExecutionOperation::MarkDispatched {
                    run_id: id,
                    writer_generation: generation,
                    action_id,
                    dispatch_id: Uuid::new_v4()
                }
            )
        )
        .is_err());
    assert!(authority
        .execute(
            &second.session,
            &command(
                recovered.revision,
                ExecutionOperation::RecordResult { proof: old_proof }
            )
        )
        .is_err());
    let proof = release(&second.session, &recovered.runs[&id], &root);
    assert!(authority
        .execute(
            &second.session,
            &command(
                recovered.revision,
                ExecutionOperation::ReconcileAndRelease { proof }
            )
        )
        .is_err());

    let proof = ActionResultProof::observed(
        &second.session,
        target(&recovered.runs[&id], action_id),
        ObservedOutcome::Succeeded,
        Uuid::new_v4(),
    );
    let resolved = apply(
        &authority,
        &second.session,
        ExecutionOperation::RecordResult { proof },
    );
    assert_eq!(
        resolved.runs[&id].lease.state,
        LeaseState::ReconciliationRequired
    );
    let proof = release(&second.session, &resolved.runs[&id], &root);
    let released = apply(
        &authority,
        &second.session,
        ExecutionOperation::ReconcileAndRelease { proof },
    );
    let fresh = reserve(released.revision, &root);
    let fresh_id = run_id(&fresh);
    let final_state = authority.execute(&second.session, &fresh).unwrap().snapshot;
    assert!(final_state.runs[&fresh_id].lease.generation > generation);
    assert_eq!(final_state.runs[&id].bindings, initial.runs[&id].bindings);
    assert_eq!(final_state.runs[&id].lease.state, LeaseState::Released);
}

#[test]
fn separate_store_handles_compete_for_one_global_workspace_reservation() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let database = directory.path().join("authority.db");
    let store = Store::open(&database, &KEY).unwrap();
    let first = ExecutionAuthority::new(&store)
        .begin_core("boot", 0)
        .unwrap();
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let other = Store::open(&database, &KEY).unwrap();
            let session = first.session.clone();
            let request = reserve(1, &root);
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                ExecutionAuthority::new(&other).execute(&session, &request)
            })
        })
        .collect();
    barrier.wait();
    let responses: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(
        responses.iter().filter(|response| response.is_ok()).count(),
        1
    );
    let authority = ExecutionAuthority::new(&store);
    assert_eq!(authority.snapshot().unwrap().runs.len(), 1);
    assert_eq!(authority.snapshot().unwrap().last_writer_generation, 1);
    assert!(authority
        .execute(&first.session, &reserve(2, &root))
        .is_err());
    assert_eq!(
        store.replay("application:execution", 0, 100).unwrap().len(),
        2
    );
}

#[test]
fn separate_store_duplicate_races_return_the_same_receipt_without_new_effects() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("authority.db");
    let store = Store::open(&database, &KEY).unwrap();
    let first = ExecutionAuthority::new(&store)
        .begin_core("boot", 0)
        .unwrap();
    let request = reserve(1, directory.path());
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let other = Store::open(&database, &KEY).unwrap();
            let session = first.session.clone();
            let request = request.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                ExecutionAuthority::new(&other)
                    .execute(&session, &request)
                    .unwrap()
            })
        })
        .collect();
    barrier.wait();
    let responses: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(responses[0].snapshot, responses[1].snapshot);
    assert_eq!(
        responses
            .iter()
            .filter(|response| response.duplicate)
            .count(),
        1
    );
    assert_eq!(
        ExecutionAuthority::new(&store).snapshot().unwrap().revision,
        2
    );
    assert_eq!(
        store.replay("application:execution", 0, 100).unwrap().len(),
        2
    );
}

#[test]
fn duplicate_startups_do_not_double_fence_and_old_startup_receipts_cannot_mint_authority() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let first = authority.begin_core("boot", 0).unwrap();
    let duplicate = authority.begin_core("boot", 0).unwrap();
    assert!(duplicate.receipt.duplicate);
    assert_eq!(duplicate.session.generation(), first.session.generation());
    let later = authority.begin_core("new-boot", 1).unwrap();
    assert!(later.session.generation() > first.session.generation());
    assert!(matches!(
        authority.begin_core("boot", 0),
        Err(Error::Permission(_))
    ));
    assert!(authority
        .execute(&duplicate.session, &reserve(2, directory.path()))
        .is_err());
    assert_eq!(authority.snapshot().unwrap().revision, 2);
}

#[test]
fn overlapping_roots_symlink_aliases_and_parent_aliases_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("parent");
    let root = parent.join("child");
    let sibling = directory.path().join("sibling");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir(&sibling).unwrap();
    let alias = directory.path().join("alias");
    std::os::unix::fs::symlink(&parent, &alias).unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let first = authority.begin_core("boot", 0).unwrap();
    authority
        .execute(&first.session, &reserve(1, &root))
        .unwrap();
    for denied in [&root, &parent, &alias, &alias.join("child")] {
        assert!(
            authority
                .execute(&first.session, &reserve(2, denied))
                .is_err(),
            "{}",
            denied.display()
        );
    }
    let second = authority
        .execute(&first.session, &reserve(2, &sibling))
        .unwrap();
    assert_eq!(second.snapshot.runs.len(), 2);
    assert_eq!(second.snapshot.last_writer_generation, 2);
}

#[test]
fn replacing_or_moving_a_reserved_root_cannot_reuse_its_authority() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let first = authority.begin_core("boot", 0).unwrap();
    let request = reserve(1, &root);
    let id = run_id(&request);
    let snapshot = authority
        .execute(&first.session, &request)
        .unwrap()
        .snapshot;
    let before = release(&first.session, &snapshot.runs[&id], &root);
    let moved = directory.path().join("moved");
    std::fs::rename(&root, &moved).unwrap();
    std::fs::create_dir(&root).unwrap();
    assert!(authority
        .execute(
            &first.session,
            &command(
                2,
                ExecutionOperation::PrepareAction {
                    run_id: id,
                    writer_generation: snapshot.runs[&id].lease.generation,
                    action_id: Uuid::new_v4(),
                    kind: ActionKind::ToolAction
                }
            )
        )
        .is_err());
    assert!(authority
        .execute(
            &first.session,
            &command(2, ExecutionOperation::ReconcileAndRelease { proof: before })
        )
        .is_err());
    let replacement = release(&first.session, &snapshot.runs[&id], &root);
    assert!(authority
        .execute(
            &first.session,
            &command(
                2,
                ExecutionOperation::ReconcileAndRelease { proof: replacement }
            )
        )
        .is_err());
    assert!(authority
        .execute(&first.session, &reserve(2, &root))
        .is_err());
    assert!(authority
        .execute(&first.session, &reserve(2, &moved))
        .is_err());
    assert_eq!(authority.snapshot().unwrap(), snapshot);
}

#[test]
fn stale_writer_generations_and_mismatched_observed_proofs_do_not_release() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let other = directory.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let first = authority.begin_core("boot", 0).unwrap();
    let reservation = reserve(1, &root);
    let id = run_id(&reservation);
    let initial = authority
        .execute(&first.session, &reservation)
        .unwrap()
        .snapshot;
    let run = &initial.runs[&id];
    for case in 0..5 {
        let proof = ReconciliationProof::observed(
            &first.session,
            id,
            if case == 0 {
                run.lease.generation + 1
            } else {
                run.lease.generation
            },
            if case == 1 {
                Uuid::new_v4()
            } else {
                run.bindings.runner_instance
            },
            if case == 2 { &other } else { &root },
            if case == 3 {
                Uuid::nil()
            } else {
                Uuid::new_v4()
            },
            if case == 4 {
                Uuid::nil()
            } else {
                Uuid::new_v4()
            },
        )
        .unwrap();
        assert!(authority
            .execute(
                &first.session,
                &command(2, ExecutionOperation::ReconcileAndRelease { proof })
            )
            .is_err());
    }
    let released = apply(
        &authority,
        &first.session,
        ExecutionOperation::ReconcileAndRelease {
            proof: release(&first.session, run, &root),
        },
    );
    let next_reservation = reserve(released.revision, &root);
    let next_id = run_id(&next_reservation);
    let next = authority
        .execute(&first.session, &next_reservation)
        .unwrap()
        .snapshot;
    assert!(authority
        .execute(
            &first.session,
            &command(
                next.revision,
                ExecutionOperation::PrepareAction {
                    run_id: next_id,
                    writer_generation: run.lease.generation,
                    action_id: Uuid::new_v4(),
                    kind: ActionKind::ToolAction
                }
            )
        )
        .is_err());
    assert!(next.runs[&next_id].lease.generation > run.lease.generation);
}

#[test]
fn dispatch_receipts_are_idempotent_and_unknown_actions_cannot_be_replayed() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let first = authority.begin_core("boot", 0).unwrap();
    let reservation = reserve(1, directory.path());
    let id = run_id(&reservation);
    let reserved = authority
        .execute(&first.session, &reservation)
        .unwrap()
        .snapshot;
    let generation = reserved.runs[&id].lease.generation;
    let action_id = Uuid::new_v4();
    apply(
        &authority,
        &first.session,
        ExecutionOperation::PrepareAction {
            run_id: id,
            writer_generation: generation,
            action_id,
            kind: ActionKind::ModelAttempt,
        },
    );
    let dispatch = command(
        3,
        ExecutionOperation::MarkDispatched {
            run_id: id,
            writer_generation: generation,
            action_id,
            dispatch_id: Uuid::new_v4(),
        },
    );
    let dispatched = authority.execute(&first.session, &dispatch).unwrap();
    let duplicate = authority.execute(&first.session, &dispatch).unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(duplicate.snapshot, dispatched.snapshot);
    let target = target(&dispatched.snapshot.runs[&id], action_id);
    let unknown = apply(
        &authority,
        &first.session,
        ExecutionOperation::MarkUnknown {
            target: target.clone(),
        },
    );
    let mut repeat = dispatch.clone();
    repeat.command_id = Uuid::new_v4().to_string();
    repeat.expected_revision = unknown.revision;
    assert!(authority.execute(&first.session, &repeat).is_err());
    assert!(authority
        .execute(
            &first.session,
            &command(
                unknown.revision,
                ExecutionOperation::PrepareAction {
                    run_id: id,
                    writer_generation: generation,
                    action_id: Uuid::new_v4(),
                    kind: ActionKind::ToolAction
                }
            )
        )
        .is_err());
    for case in 0..3 {
        let mut wrong = target.clone();
        match case {
            0 => wrong.dispatch_id = Some(Uuid::new_v4()),
            1 => wrong.runner_instance = Uuid::new_v4(),
            _ => wrong.writer_generation += 1,
        }
        let proof = ActionResultProof::observed(
            &first.session,
            wrong,
            ObservedOutcome::Failed,
            Uuid::new_v4(),
        );
        assert!(authority
            .execute(
                &first.session,
                &command(unknown.revision, ExecutionOperation::RecordResult { proof })
            )
            .is_err());
    }
    let proof = ActionResultProof::observed(
        &first.session,
        target.clone(),
        ObservedOutcome::NotExecuted,
        Uuid::new_v4(),
    );
    let resolved = apply(
        &authority,
        &first.session,
        ExecutionOperation::RecordResult { proof },
    );
    assert_eq!(
        resolved.runs[&id].actions[&action_id].state,
        ExecutionActionState::NotExecuted
    );
    let proof = ActionResultProof::observed(
        &first.session,
        target,
        ObservedOutcome::Succeeded,
        Uuid::new_v4(),
    );
    assert!(authority
        .execute(
            &first.session,
            &command(
                resolved.revision,
                ExecutionOperation::RecordResult { proof }
            )
        )
        .is_err());
    // Duplicate historical dispatch is a receipt only, even after reconciliation.
    assert!(
        authority
            .execute(&first.session, &dispatch)
            .unwrap()
            .duplicate
    );
    assert_eq!(authority.snapshot().unwrap(), resolved);
}

#[test]
fn prepared_actions_survive_restart_and_require_observed_nonexecution_before_release() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let first = authority.begin_core("boot", 0).unwrap();
    let reservation = reserve(1, directory.path());
    let id = run_id(&reservation);
    let reserved = authority
        .execute(&first.session, &reservation)
        .unwrap()
        .snapshot;
    let action_id = Uuid::new_v4();
    apply(
        &authority,
        &first.session,
        ExecutionOperation::PrepareAction {
            run_id: id,
            writer_generation: reserved.runs[&id].lease.generation,
            action_id,
            kind: ActionKind::ToolAction,
        },
    );
    let restarted = authority.begin_core("restart", 3).unwrap();
    let run = &restarted.receipt.snapshot.runs[&id];
    assert_eq!(
        run.actions[&action_id].state,
        ExecutionActionState::Prepared
    );
    let proof = ActionResultProof::observed(
        &restarted.session,
        target(run, action_id),
        ObservedOutcome::Succeeded,
        Uuid::new_v4(),
    );
    assert!(authority
        .execute(
            &restarted.session,
            &command(4, ExecutionOperation::RecordResult { proof })
        )
        .is_err());
    let proof = ActionResultProof::observed(
        &restarted.session,
        target(run, action_id),
        ObservedOutcome::NotExecuted,
        Uuid::new_v4(),
    );
    let resolved = apply(
        &authority,
        &restarted.session,
        ExecutionOperation::RecordResult { proof },
    );
    let proof = release(&restarted.session, &resolved.runs[&id], directory.path());
    let released = apply(
        &authority,
        &restarted.session,
        ExecutionOperation::ReconcileAndRelease { proof },
    );
    assert_eq!(released.runs[&id].lease.state, LeaseState::Released);
}

#[test]
fn command_mutation_stale_revision_and_invalid_bindings_never_commit() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let first = authority.begin_core("boot", 0).unwrap();
    let mut invalid = reserve(1, directory.path());
    if let ExecutionOperation::ReserveWriter { bindings, .. } = &mut invalid.operation {
        bindings.connection.generation = 0;
    }
    assert!(authority.execute(&first.session, &invalid).is_err());
    let request = reserve(1, directory.path());
    let initial = authority
        .execute(&first.session, &request)
        .unwrap()
        .snapshot;
    let mut reused = request.clone();
    if let ExecutionOperation::ReserveWriter { bindings, .. } = &mut reused.operation {
        bindings.supervisor.as_mut().unwrap().generation += 1;
    }
    assert!(matches!(
        authority.execute(&first.session, &reused),
        Err(Error::InvalidInput(_))
    ));
    let stale = reserve(1, directory.path());
    assert!(matches!(
        authority.execute(&first.session, &stale),
        Err(Error::StaleRevision { .. })
    ));
    assert_eq!(authority.snapshot().unwrap(), initial);
    assert_eq!(
        store.replay("application:execution", 0, 100).unwrap().len(),
        2
    );
}
