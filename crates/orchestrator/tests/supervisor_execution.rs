//! SQLCipher-backed authority tests. Proofs below are synthetic observations;
//! these tests do not qualify a provider or establish process containment.
use codeswitch_orchestrator::{execution::*, Error};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::Store;
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{Arc, Barrier},
};
use uuid::Uuid;

const KEY: [u8; 32] = [82; 32];
const PROJECTION: &str = "execution.authority.v1";

fn supervisor_bindings() -> SupervisorRunBindings {
    SupervisorRunBindings {
        project_id: Uuid::new_v4(),
        conversation_id: Uuid::new_v4(),
        supervisor_id: Uuid::new_v4(),
        team_id: Uuid::new_v4(),
        supervisor_generation: 1,
        phase: SupervisorRunPhase::Planning {
            objective_revision: 1,
            draft_revision: 0,
        },
        connection: ConnectionBinding {
            id: Uuid::new_v4(),
            generation: 1,
            provider: ProviderKind::Codex,
            account_fingerprint: "a".repeat(64),
            runtime_version: "supervisor-fixture-1".into(),
            configuration_digest: "b".repeat(64),
        },
        policy_revision: 1,
        runner_instance: Uuid::new_v4(),
    }
}

fn worker_bindings() -> RunBindings {
    let supervisor = supervisor_bindings();
    RunBindings {
        assignment_id: Uuid::new_v4(),
        assignment_generation: 1,
        connection: supervisor.connection,
        supervisor: None,
        policy_revision: 1,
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

fn denied(
    authority: &ExecutionAuthority<'_>,
    session: &CoreSession,
    operation: ExecutionOperation,
) {
    let before = authority.snapshot().unwrap();
    assert!(authority
        .execute(session, &command(before.revision, operation))
        .is_err());
    assert_eq!(
        authority.snapshot().unwrap(),
        before,
        "rejected operations must not mutate authority"
    );
}

fn register(
    authority: &ExecutionAuthority<'_>,
    session: &CoreSession,
    bindings: SupervisorRunBindings,
) -> SupervisorExecutionRun {
    let run_id = Uuid::new_v4();
    apply(
        authority,
        session,
        ExecutionOperation::RegisterSupervisor { run_id, bindings },
    )
    .supervisor_runs[&run_id]
        .clone()
}

fn prepare(
    authority: &ExecutionAuthority<'_>,
    session: &CoreSession,
    run: &SupervisorExecutionRun,
) -> SupervisorExecutionRun {
    apply(
        authority,
        session,
        ExecutionOperation::PrepareSupervisorAction {
            run_id: run.id,
            generation: run.generation,
            action_id: Uuid::new_v4(),
            kind: ActionKind::ModelAttempt,
        },
    )
    .supervisor_runs[&run.id]
        .clone()
}

fn action_id(run: &SupervisorExecutionRun) -> Uuid {
    assert_eq!(run.actions.len(), 1);
    *run.actions.keys().next().unwrap()
}

fn target(run: &SupervisorExecutionRun) -> SupervisorActionTarget {
    let action_id = action_id(run);
    SupervisorActionTarget {
        run_id: run.id,
        generation: run.generation,
        runner_instance: run.bindings.runner_instance,
        action_id,
        dispatch_id: run.actions[&action_id].dispatch_id,
    }
}

fn dispatch(
    authority: &ExecutionAuthority<'_>,
    session: &CoreSession,
    run: &SupervisorExecutionRun,
) -> SupervisorExecutionRun {
    apply(
        authority,
        session,
        ExecutionOperation::MarkSupervisorDispatched {
            run_id: run.id,
            generation: run.generation,
            action_id: action_id(run),
            dispatch_id: Uuid::new_v4(),
        },
    )
    .supervisor_runs[&run.id]
        .clone()
}

fn result(
    session: &CoreSession,
    run: &SupervisorExecutionRun,
    outcome: ObservedOutcome,
) -> ExecutionOperation {
    ExecutionOperation::RecordSupervisorResult {
        proof: SupervisorActionResultProof::observed(session, target(run), outcome, Uuid::new_v4()),
    }
}

fn close(session: &CoreSession, run: &SupervisorExecutionRun) -> ExecutionOperation {
    ExecutionOperation::ReconcileSupervisor {
        proof: SupervisorReconciliationProof::observed(
            session,
            run.id,
            run.generation,
            run.bindings.runner_instance,
            Uuid::new_v4(),
            Uuid::new_v4(),
        ),
    }
}

fn reserve(authority: &ExecutionAuthority<'_>, session: &CoreSession, root: &Path) -> ExecutionRun {
    let run_id = Uuid::new_v4();
    apply(
        authority,
        session,
        ExecutionOperation::ReserveWriter {
            run_id,
            root: root.into(),
            bindings: worker_bindings(),
        },
    )
    .runs[&run_id]
        .clone()
}

#[test]
fn initial_planning_accepts_draft_zero_without_a_workspace_or_writer_generation() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    let bindings = supervisor_bindings();
    let run = register(&authority, &boot.session, bindings.clone());
    assert_eq!(run.bindings, bindings);
    assert_eq!(run.state, SupervisorRunState::Active);
    let run = prepare(&authority, &boot.session, &run);
    denied(
        &authority,
        &boot.session,
        result(&boot.session, &run, ObservedOutcome::Succeeded),
    );
    let run = dispatch(&authority, &boot.session, &run);
    let resolved = apply(
        &authority,
        &boot.session,
        result(&boot.session, &run, ObservedOutcome::Succeeded),
    );
    assert_eq!(
        resolved.supervisor_runs[&run.id].state,
        SupervisorRunState::Active,
        "completion does not prove stop or reconciliation"
    );
    let closed = apply(&authority, &boot.session, close(&boot.session, &run));
    assert_eq!(
        closed.supervisor_runs[&run.id].state,
        SupervisorRunState::Closed
    );
    assert!(closed.supervisor_runs[&run.id].close_evidence.is_some());
    assert!(closed.runs.is_empty());
    assert_eq!(closed.last_writer_generation, 0);
    assert_eq!(closed.last_supervisor_run_generation, 1);
    let serialized = serde_json::to_value(&closed.supervisor_runs[&run.id]).unwrap();
    assert_eq!(
        serialized["bindings"]["phase"],
        json!({"type":"planning", "objectiveRevision":1, "draftRevision":0})
    );
    assert!(serialized.get("lease").is_none());
    assert!(serialized["bindings"].get("assignmentId").is_none());
}

#[test]
fn supervisor_authority_requires_complete_phase_specific_bindings() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    for case in 0..15 {
        let mut bindings = supervisor_bindings();
        match case {
            0 => {
                bindings.phase = SupervisorRunPhase::Planning {
                    objective_revision: 0,
                    draft_revision: 1,
                }
            }
            1 => {
                bindings.phase = SupervisorRunPhase::Review {
                    approved_plan_revision: 0,
                }
            }
            2 => bindings.project_id = Uuid::nil(),
            3 => bindings.conversation_id = Uuid::nil(),
            4 => bindings.supervisor_id = Uuid::nil(),
            5 => bindings.team_id = Uuid::nil(),
            6 => bindings.runner_instance = Uuid::nil(),
            7 => bindings.supervisor_generation = 0,
            8 => bindings.policy_revision = 0,
            9 => bindings.connection.id = Uuid::nil(),
            10 => bindings.connection.generation = 0,
            11 => bindings.connection.account_fingerprint = "A".repeat(64),
            12 => bindings.connection.configuration_digest = "short".into(),
            13 => bindings.connection.runtime_version = "version\0hidden".into(),
            14 => bindings.connection.runtime_version = "x".repeat(257),
            _ => unreachable!(),
        }
        denied(
            &authority,
            &boot.session,
            ExecutionOperation::RegisterSupervisor {
                run_id: Uuid::new_v4(),
                bindings,
            },
        );
    }
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::RegisterSupervisor {
            run_id: Uuid::nil(),
            bindings: supervisor_bindings(),
        },
    );
    let mut review = supervisor_bindings();
    review.phase = SupervisorRunPhase::Review {
        approved_plan_revision: 9,
    };
    review.connection.provider = ProviderKind::Claude;
    let run = register(&authority, &boot.session, review);
    assert_eq!(
        run.bindings.phase,
        SupervisorRunPhase::Review {
            approved_plan_revision: 9
        }
    );
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::PrepareSupervisorAction {
            run_id: run.id,
            generation: run.generation,
            action_id: Uuid::new_v4(),
            kind: ActionKind::ToolAction,
        },
    );
    let run = prepare(&authority, &boot.session, &run);
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::PrepareSupervisorAction {
            run_id: run.id,
            generation: run.generation,
            action_id: Uuid::new_v4(),
            kind: ActionKind::ModelAttempt,
        },
    );
}

#[test]
fn sqlcipher_reopen_fences_supervisor_and_requires_resolution_before_new_generation() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("authority.db");
    let store = Store::open(&database, &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    let run = register(&authority, &boot.session, supervisor_bindings());
    let run = prepare(&authority, &boot.session, &run);
    let run = dispatch(&authority, &boot.session, &run);
    let old_result = result(&boot.session, &run, ObservedOutcome::Succeeded);
    let old_close = close(&boot.session, &run);
    let before = authority.snapshot().unwrap();
    drop(store);
    assert!(Store::open(&database, &[83; 32]).is_err());
    let store = Store::open(&database, &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    assert_eq!(
        authority.snapshot().unwrap(),
        before,
        "opening a connection must not fence execution"
    );
    let restarted = authority.begin_core("restart", before.revision).unwrap();
    let recovered = &restarted.receipt.snapshot.supervisor_runs[&run.id];
    assert_eq!(recovered.bindings, run.bindings);
    assert_eq!(recovered.generation, run.generation);
    assert_eq!(recovered.state, SupervisorRunState::ReconciliationRequired);
    assert_eq!(
        recovered.actions[&action_id(&run)].state,
        ExecutionActionState::Unknown
    );
    assert!(matches!(
        authority.begin_core("boot", 0),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        authority.execute(
            &boot.session,
            &command(restarted.receipt.snapshot.revision, old_result.clone())
        ),
        Err(Error::Permission(_))
    ));
    denied(&authority, &restarted.session, old_result);
    denied(&authority, &restarted.session, old_close);
    denied(
        &authority,
        &restarted.session,
        close(&restarted.session, &run),
    );
    denied(
        &authority,
        &restarted.session,
        ExecutionOperation::MarkSupervisorDispatched {
            run_id: run.id,
            generation: run.generation,
            action_id: action_id(&run),
            dispatch_id: Uuid::new_v4(),
        },
    );
    let mut successor = run.bindings.clone();
    successor.supervisor_generation += 1;
    successor.supervisor_id = Uuid::new_v4();
    successor.runner_instance = Uuid::new_v4();
    denied(
        &authority,
        &restarted.session,
        ExecutionOperation::RegisterSupervisor {
            run_id: Uuid::new_v4(),
            bindings: successor.clone(),
        },
    );
    let resolved = apply(
        &authority,
        &restarted.session,
        result(&restarted.session, &run, ObservedOutcome::Failed),
    );
    assert_eq!(
        resolved.supervisor_runs[&run.id].state,
        SupervisorRunState::ReconciliationRequired
    );
    denied(
        &authority,
        &restarted.session,
        ExecutionOperation::RegisterSupervisor {
            run_id: Uuid::new_v4(),
            bindings: successor.clone(),
        },
    );
    apply(
        &authority,
        &restarted.session,
        close(&restarted.session, &run),
    );
    let next = register(&authority, &restarted.session, successor);
    assert!(next.generation > run.generation);
    assert_eq!(
        next.admitted_core_generation,
        restarted.session.generation()
    );
    denied(
        &authority,
        &restarted.session,
        result(&restarted.session, &run, ObservedOutcome::Succeeded),
    );
    assert_eq!(authority.snapshot().unwrap().last_writer_generation, 0);
}

#[test]
fn prepared_supervisor_survives_restart_as_unsubmitted_and_needs_nonexecution_proof() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    let run = register(&authority, &boot.session, supervisor_bindings());
    let run = prepare(&authority, &boot.session, &run);
    let restarted = authority
        .begin_core("restart", authority.snapshot().unwrap().revision)
        .unwrap();
    assert_eq!(
        restarted.receipt.snapshot.supervisor_runs[&run.id].actions[&action_id(&run)].state,
        ExecutionActionState::Prepared
    );
    denied(
        &authority,
        &restarted.session,
        close(&restarted.session, &run),
    );
    denied(
        &authority,
        &restarted.session,
        result(&restarted.session, &run, ObservedOutcome::Failed),
    );
    denied(
        &authority,
        &restarted.session,
        result(&restarted.session, &run, ObservedOutcome::Succeeded),
    );
    denied(
        &authority,
        &restarted.session,
        ExecutionOperation::MarkSupervisorDispatched {
            run_id: run.id,
            generation: run.generation,
            action_id: action_id(&run),
            dispatch_id: Uuid::new_v4(),
        },
    );
    apply(
        &authority,
        &restarted.session,
        result(&restarted.session, &run, ObservedOutcome::NotExecuted),
    );
    let closed = apply(
        &authority,
        &restarted.session,
        close(&restarted.session, &run),
    );
    assert_eq!(
        closed.supervisor_runs[&run.id].state,
        SupervisorRunState::Closed
    );
    assert_eq!(
        closed.supervisor_runs[&run.id].actions[&action_id(&run)].dispatch_id,
        None
    );
}

#[test]
fn same_team_waits_for_stop_and_reconciliation_but_independent_worker_is_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("worker");
    std::fs::create_dir(&root).unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    let worker = reserve(&authority, &boot.session, &root);
    let run = register(&authority, &boot.session, supervisor_bindings());
    let run = prepare(&authority, &boot.session, &run);
    let run = dispatch(&authority, &boot.session, &run);
    apply(
        &authority,
        &boot.session,
        ExecutionOperation::MarkSupervisorUnknown {
            target: target(&run),
        },
    );
    for generation in [
        run.bindings.supervisor_generation,
        run.bindings.supervisor_generation + 1,
    ] {
        let mut next = run.bindings.clone();
        next.supervisor_generation = generation;
        next.runner_instance = Uuid::new_v4();
        denied(
            &authority,
            &boot.session,
            ExecutionOperation::RegisterSupervisor {
                run_id: Uuid::new_v4(),
                bindings: next,
            },
        );
    }
    denied(&authority, &boot.session, close(&boot.session, &run));
    apply(
        &authority,
        &boot.session,
        result(&boot.session, &run, ObservedOutcome::Succeeded),
    );
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::RegisterSupervisor {
            run_id: Uuid::new_v4(),
            bindings: run.bindings.clone(),
        },
    );
    apply(&authority, &boot.session, close(&boot.session, &run));
    let mut successor = run.bindings.clone();
    successor.runner_instance = Uuid::new_v4();
    let next = register(&authority, &boot.session, successor);
    assert!(next.generation > run.generation);
    let final_state = authority.snapshot().unwrap();
    assert_eq!(final_state.runs[&worker.id], worker);
    assert_eq!(final_state.last_writer_generation, worker.lease.generation);
}

#[test]
fn supervisor_lineage_cannot_regress_or_rebind_a_team_after_closing() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    let mut bindings = supervisor_bindings();
    bindings.supervisor_generation = 7;
    let run = register(&authority, &boot.session, bindings);
    apply(&authority, &boot.session, close(&boot.session, &run));
    for case in 0..4 {
        let mut next = run.bindings.clone();
        match case {
            0 => next.supervisor_generation -= 1,
            1 => next.supervisor_id = Uuid::new_v4(),
            2 => {
                next.project_id = Uuid::new_v4();
                next.supervisor_generation += 1;
            }
            3 => {
                next.conversation_id = Uuid::new_v4();
                next.supervisor_generation += 1;
            }
            _ => unreachable!(),
        }
        denied(
            &authority,
            &boot.session,
            ExecutionOperation::RegisterSupervisor {
                run_id: Uuid::new_v4(),
                bindings: next,
            },
        );
    }
    let mut successor = run.bindings.clone();
    successor.supervisor_generation += 1;
    successor.supervisor_id = Uuid::new_v4();
    successor.runner_instance = Uuid::new_v4();
    register(&authority, &boot.session, successor);
}

#[test]
fn result_and_close_proofs_must_match_exact_supervisor_attempt_and_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    let run = register(&authority, &boot.session, supervisor_bindings());
    let run = prepare(&authority, &boot.session, &run);
    let run = dispatch(&authority, &boot.session, &run);
    for case in 0..6 {
        let mut wrong = target(&run);
        let mut evidence = Uuid::new_v4();
        match case {
            0 => wrong.run_id = Uuid::new_v4(),
            1 => wrong.generation += 1,
            2 => wrong.runner_instance = Uuid::new_v4(),
            3 => wrong.action_id = Uuid::new_v4(),
            4 => wrong.dispatch_id = Some(Uuid::new_v4()),
            5 => evidence = Uuid::nil(),
            _ => unreachable!(),
        }
        denied(
            &authority,
            &boot.session,
            ExecutionOperation::RecordSupervisorResult {
                proof: SupervisorActionResultProof::observed(
                    &boot.session,
                    wrong,
                    ObservedOutcome::Succeeded,
                    evidence,
                ),
            },
        );
    }
    let mut absent_dispatch = target(&run);
    absent_dispatch.dispatch_id = None;
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::MarkSupervisorUnknown {
            target: absent_dispatch,
        },
    );
    apply(
        &authority,
        &boot.session,
        result(&boot.session, &run, ObservedOutcome::Succeeded),
    );
    denied(
        &authority,
        &boot.session,
        result(&boot.session, &run, ObservedOutcome::Failed),
    );
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::MarkSupervisorUnknown {
            target: target(&run),
        },
    );
    for case in 0..5 {
        let mut run_id = run.id;
        let mut generation = run.generation;
        let mut runner_instance = run.bindings.runner_instance;
        let mut stopped = Uuid::new_v4();
        let mut reconciled = Uuid::new_v4();
        match case {
            0 => run_id = Uuid::new_v4(),
            1 => generation += 1,
            2 => runner_instance = Uuid::new_v4(),
            3 => stopped = Uuid::nil(),
            4 => reconciled = Uuid::nil(),
            _ => unreachable!(),
        }
        denied(
            &authority,
            &boot.session,
            ExecutionOperation::ReconcileSupervisor {
                proof: SupervisorReconciliationProof::observed(
                    &boot.session,
                    run_id,
                    generation,
                    runner_instance,
                    stopped,
                    reconciled,
                ),
            },
        );
    }
    apply(&authority, &boot.session, close(&boot.session, &run));
    denied(&authority, &boot.session, close(&boot.session, &run));
    denied(
        &authority,
        &boot.session,
        result(&boot.session, &run, ObservedOutcome::Succeeded),
    );
}

fn concurrent_requests(
    database: &Path,
    session: &CoreSession,
    requests: Vec<ExecutionCommand>,
) -> Vec<Result<ExecutionReceipt, Error>> {
    let barrier = Arc::new(Barrier::new(requests.len() + 1));
    let handles: Vec<_> = requests
        .into_iter()
        .map(|request| {
            let store = Store::open(database, &KEY).unwrap();
            let session = session.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                ExecutionAuthority::new(&store).execute(&session, &request)
            })
        })
        .collect();
    barrier.wait();
    handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect()
}

#[test]
fn concurrent_registration_and_dispatch_duplicates_preserve_original_receipt_once() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("authority.db");
    let store = Store::open(&database, &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    let run_id = Uuid::new_v4();
    let registration = command(
        1,
        ExecutionOperation::RegisterSupervisor {
            run_id,
            bindings: supervisor_bindings(),
        },
    );
    let receipts: Vec<_> = concurrent_requests(
        &database,
        &boot.session,
        vec![registration.clone(), registration.clone()],
    )
    .into_iter()
    .map(Result::unwrap)
    .collect();
    assert_eq!(receipts[0].snapshot, receipts[1].snapshot);
    assert_eq!(
        receipts.iter().filter(|receipt| receipt.duplicate).count(),
        1
    );
    let run = prepare(
        &authority,
        &boot.session,
        &receipts[0].snapshot.supervisor_runs[&run_id],
    );
    let dispatch = command(
        authority.snapshot().unwrap().revision,
        ExecutionOperation::MarkSupervisorDispatched {
            run_id,
            generation: run.generation,
            action_id: action_id(&run),
            dispatch_id: Uuid::new_v4(),
        },
    );
    let receipts: Vec<_> = concurrent_requests(
        &database,
        &boot.session,
        vec![dispatch.clone(), dispatch.clone()],
    )
    .into_iter()
    .map(Result::unwrap)
    .collect();
    assert_eq!(receipts[0].snapshot, receipts[1].snapshot);
    assert_eq!(
        receipts.iter().filter(|receipt| receipt.duplicate).count(),
        1
    );
    assert_eq!(
        authority.snapshot().unwrap().last_supervisor_run_generation,
        1
    );
    assert_eq!(
        store.replay("application:execution", 0, 100).unwrap().len(),
        4
    );
    let run = receipts[0].snapshot.supervisor_runs[&run_id].clone();
    let unknown = apply(
        &authority,
        &boot.session,
        ExecutionOperation::MarkSupervisorUnknown {
            target: target(&run),
        },
    );
    let duplicate = authority.execute(&boot.session, &dispatch).unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(
        duplicate.snapshot, receipts[0].snapshot,
        "a duplicate is historical evidence, not revived authority"
    );
    assert_eq!(authority.snapshot().unwrap(), unknown);
    let mut reused = dispatch;
    reused.expected_revision = unknown.revision;
    assert!(
        authority.execute(&boot.session, &reused).is_err(),
        "reusing a command ID with changed arguments must fail"
    );
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::MarkSupervisorDispatched {
            run_id,
            generation: run.generation,
            action_id: action_id(&run),
            dispatch_id: Uuid::new_v4(),
        },
    );
}

#[test]
fn separate_store_handles_admit_only_one_supervisor_for_the_team() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("authority.db");
    let store = Store::open(&database, &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    let bindings = supervisor_bindings();
    let first = command(
        1,
        ExecutionOperation::RegisterSupervisor {
            run_id: Uuid::new_v4(),
            bindings: bindings.clone(),
        },
    );
    let mut next_bindings = bindings;
    next_bindings.supervisor_generation += 1;
    next_bindings.runner_instance = Uuid::new_v4();
    let second = command(
        1,
        ExecutionOperation::RegisterSupervisor {
            run_id: Uuid::new_v4(),
            bindings: next_bindings,
        },
    );
    let requests = [first, second];
    let results = concurrent_requests(&database, &boot.session, requests.to_vec());
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    let loser = results.iter().position(Result::is_err).unwrap();
    denied(&authority, &boot.session, requests[loser].operation.clone());
    let snapshot = authority.snapshot().unwrap();
    assert_eq!(snapshot.supervisor_runs.len(), 1);
    assert_eq!(snapshot.last_supervisor_run_generation, 1);
    assert_eq!(snapshot.last_writer_generation, 0);
    assert_eq!(
        store.replay("application:execution", 0, 100).unwrap().len(),
        2
    );
}

#[test]
fn worker_and_supervisor_authority_and_dispatch_identities_cannot_cross_scopes() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("worker");
    std::fs::create_dir(&root).unwrap();
    let store = Store::open(directory.path().join("authority.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    let worker = reserve(&authority, &boot.session, &root);
    let supervisor = register(&authority, &boot.session, supervisor_bindings());
    let supervisor = prepare(&authority, &boot.session, &supervisor);
    let worker_action = Uuid::new_v4();
    apply(
        &authority,
        &boot.session,
        ExecutionOperation::PrepareAction {
            run_id: worker.id,
            writer_generation: worker.lease.generation,
            action_id: worker_action,
            kind: ActionKind::ModelAttempt,
        },
    );
    for operation in [
        ExecutionOperation::PrepareAction {
            run_id: supervisor.id,
            writer_generation: supervisor.generation,
            action_id: Uuid::new_v4(),
            kind: ActionKind::ToolAction,
        },
        ExecutionOperation::PrepareSupervisorAction {
            run_id: worker.id,
            generation: worker.lease.generation,
            action_id: Uuid::new_v4(),
            kind: ActionKind::ModelAttempt,
        },
        ExecutionOperation::RegisterSupervisor {
            run_id: worker.id,
            bindings: supervisor_bindings(),
        },
        ExecutionOperation::ReserveWriter {
            run_id: supervisor.id,
            root: root.clone(),
            bindings: worker_bindings(),
        },
        ExecutionOperation::MarkDispatched {
            run_id: supervisor.id,
            writer_generation: supervisor.generation,
            action_id: action_id(&supervisor),
            dispatch_id: Uuid::new_v4(),
        },
        ExecutionOperation::MarkSupervisorDispatched {
            run_id: worker.id,
            generation: worker.lease.generation,
            action_id: worker_action,
            dispatch_id: Uuid::new_v4(),
        },
    ] {
        denied(&authority, &boot.session, operation);
    }
    let worker_target = ActionTarget {
        run_id: supervisor.id,
        writer_generation: supervisor.generation,
        runner_instance: supervisor.bindings.runner_instance,
        action_id: action_id(&supervisor),
        dispatch_id: None,
    };
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::RecordResult {
            proof: ActionResultProof::observed(
                &boot.session,
                worker_target,
                ObservedOutcome::NotExecuted,
                Uuid::new_v4(),
            ),
        },
    );
    let supervisor_target = SupervisorActionTarget {
        run_id: worker.id,
        generation: worker.lease.generation,
        runner_instance: worker.bindings.runner_instance,
        action_id: worker_action,
        dispatch_id: None,
    };
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::RecordSupervisorResult {
            proof: SupervisorActionResultProof::observed(
                &boot.session,
                supervisor_target,
                ObservedOutcome::NotExecuted,
                Uuid::new_v4(),
            ),
        },
    );
    let first_dispatch = Uuid::new_v4();
    apply(
        &authority,
        &boot.session,
        ExecutionOperation::MarkDispatched {
            run_id: worker.id,
            writer_generation: worker.lease.generation,
            action_id: worker_action,
            dispatch_id: first_dispatch,
        },
    );
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::MarkSupervisorDispatched {
            run_id: supervisor.id,
            generation: supervisor.generation,
            action_id: action_id(&supervisor),
            dispatch_id: first_dispatch,
        },
    );
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::MarkSupervisorDispatched {
            run_id: supervisor.id,
            generation: supervisor.generation,
            action_id: action_id(&supervisor),
            dispatch_id: Uuid::nil(),
        },
    );
    let supervisor = dispatch(&authority, &boot.session, &supervisor);
    let tool_action = Uuid::new_v4();
    apply(
        &authority,
        &boot.session,
        ExecutionOperation::PrepareAction {
            run_id: worker.id,
            writer_generation: worker.lease.generation,
            action_id: tool_action,
            kind: ActionKind::ToolAction,
        },
    );
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::MarkDispatched {
            run_id: worker.id,
            writer_generation: worker.lease.generation,
            action_id: tool_action,
            dispatch_id: target(&supervisor).dispatch_id.unwrap(),
        },
    );
    let mut newer_worker = worker.bindings.clone();
    newer_worker.runner_instance = Uuid::new_v4();
    denied(
        &authority,
        &boot.session,
        ExecutionOperation::ReserveWriter {
            run_id: worker.id,
            root,
            bindings: newer_worker,
        },
    );
}

#[test]
fn legacy_worker_projection_and_receipt_keep_their_original_serialized_shape() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("authority.db");
    let store = Store::open(&database, &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let boot = authority.begin_core("boot", 0).unwrap();
    let worker_id = Uuid::new_v4();
    let request = command(
        1,
        ExecutionOperation::ReserveWriter {
            run_id: worker_id,
            root: directory.path().into(),
            bindings: worker_bindings(),
        },
    );
    let worker_receipt = authority.execute(&boot.session, &request).unwrap();
    let worker = &worker_receipt.snapshot.runs[&worker_id];
    // This is the pre-supervisor projection contract, assembled without using
    // ExecutionSnapshot serialization to determine which keys should exist.
    let legacy = json!({
        "revision": 2, "coreGeneration": boot.session.generation(), "coreInstance": boot.session.instance(),
        "lastWriterGeneration": worker.lease.generation,
        "runs": { worker_id.to_string(): {
            "id": worker_id, "bindings": worker.bindings, "lease": worker.lease,
            "actions": {}, "releaseEvidence": null,
        } },
    });
    let raw_receipt = store
        .load_command_projection(PROJECTION, &request.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(raw_receipt["snapshot"], legacy);
    assert_eq!(
        serde_json::to_value(&worker_receipt.snapshot).unwrap(),
        legacy
    );
    let migrated: ExecutionSnapshot = serde_json::from_value(legacy.clone()).unwrap();
    assert!(migrated.supervisor_runs.is_empty());
    assert_eq!(migrated.last_supervisor_run_generation, 0);
    assert_eq!(serde_json::to_value(migrated).unwrap(), legacy);
    // Force a real SQLCipher close/open while preserving the same core lifecycle.
    drop(store);
    let store = Store::open(&database, &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    assert_eq!(
        serde_json::to_value(authority.snapshot().unwrap()).unwrap(),
        legacy
    );
    let supervisor = register(&authority, &boot.session, supervisor_bindings());
    let current = authority.snapshot().unwrap();
    assert_eq!(current.runs[&worker_id], *worker);
    assert!(current.supervisor_runs.contains_key(&supervisor.id));
    let duplicate = authority.execute(&boot.session, &request).unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(serde_json::to_value(&duplicate.snapshot).unwrap(), legacy);
    let historical: Value = store
        .load_command_projection(PROJECTION, &request.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(historical, raw_receipt);
    assert_eq!(
        authority.snapshot().unwrap(),
        current,
        "replaying an old worker receipt cannot erase supervisor state"
    );
}
