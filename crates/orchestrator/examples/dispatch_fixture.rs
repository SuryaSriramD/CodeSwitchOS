//! Opt-in, synthetic-only execution integration harness. Never used by desktop IPC.
//! Usage: dispatch_fixture run <trusted-helper> <new-empty-directory> [hold]
//!        dispatch_fixture recover <previous-fixture-directory>
//! Files are synthetic; the database uses a public fixture key and is not a user store.
use base64::{engine::general_purpose::STANDARD, Engine};
use codeswitch_orchestrator::{context::*, context_delivery::*, execution::*};
use codeswitch_providers::ProviderKind;
use codeswitch_runner::{
    ClientPoll, RunnerBinding, RunnerClient, RunnerCommand, RunnerIoMode, RunnerLaunch,
    RunnerPolicy, RunnerScope, PROTOCOL_VERSION,
};
use codeswitch_storage::{NewEvent, Store};
use codeswitch_workspace::{capture, materialize, SnapshotLimits};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

const KEY: [u8; 32] = [77; 32];
const MARKER: &str = "CodeSwitchOS synthetic dispatch fixture v1";
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().collect();
    match arguments.get(1).map(String::as_str) {
        Some("run") if arguments.len() == 4 || (arguments.len() == 5 && arguments[4] == "hold") => {
            run(
                Path::new(&arguments[2]),
                Path::new(&arguments[3]),
                arguments.len() == 5,
            )
        }
        Some("recover") if arguments.len() == 3 => recover(Path::new(&arguments[2])),
        _ => Err(
            "Use run <helper> <empty-fixture-directory> [hold], or recover <fixture-directory>"
                .into(),
        ),
    }
}

fn run(helper: &Path, directory: &Path, hold: bool) -> Result<()> {
    if !helper.is_absolute()
        || !helper.is_file()
        || !directory.is_absolute()
        || !directory.is_dir()
        || fs::read_dir(directory)?.next().is_some()
    {
        return Err(
            "The helper must exist and the fixture directory must be empty and absolute".into(),
        );
    }
    let directory = directory.canonicalize()?;
    fs::write(directory.join("fixture-marker"), MARKER)?;
    let source = directory.join("source");
    fs::create_dir(&source)?;
    let repository = git2::Repository::init(&source)?;
    fs::write(
        source.join("README.md"),
        "Synthetic CodeSwitchOS dispatch evidence.\n",
    )?;
    let mut index = repository.index()?;
    index.add_path(Path::new("README.md"))?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repository.find_tree(tree_id)?;
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid")?;
    repository.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "Fixture baseline",
        &tree,
        &[],
    )?;
    let snapshot = capture(&source, &[], SnapshotLimits::default())?;
    let workspace = directory.join("managed-repository");
    materialize(&snapshot, &workspace)?;
    if !snapshot.verify_source()?.is_clean() {
        return Err("Source drifted".into());
    }

    let store = Store::open(directory.join("fixture.db"), &KEY)?;
    let execution = ExecutionAuthority::new(&store);
    let session = execution.begin_core("fixture-boot", 0)?.session;
    let run_id = Uuid::new_v4();
    let action_id = Uuid::new_v4();
    let assignment = Uuid::new_v4();
    let account = Uuid::new_v4();
    let team = Uuid::new_v4();
    let runner = Uuid::new_v4();
    let reserve = ExecutionCommand {
        command_id: "fixture-reserve".into(),
        expected_revision: 1,
        operation: ExecutionOperation::ReserveWriter {
            run_id,
            root: workspace.clone(),
            bindings: RunBindings {
                assignment_id: assignment,
                assignment_generation: 1,
                connection: ConnectionBinding {
                    id: account,
                    generation: 1,
                    provider: ProviderKind::Codex,
                    account_fingerprint: format!(
                        "{:x}",
                        Sha256::digest(b"synthetic-fixture-account")
                    ),
                    runtime_version: "fixture-runtime".into(),
                    configuration_digest: "a".repeat(64),
                },
                supervisor: Some(SupervisorBinding {
                    team_id: team,
                    generation: 1,
                    approved_plan_revision: 1,
                }),
                policy_revision: 1,
                runner_instance: runner,
            },
        },
    };
    let reserved = execution.execute(&session, &reserve)?.snapshot;
    let writer = reserved.runs[&run_id].lease.generation;
    execution.execute(
        &session,
        &ExecutionCommand {
            command_id: "fixture-prepare".into(),
            expected_revision: reserved.revision,
            operation: ExecutionOperation::PrepareAction {
                run_id,
                writer_generation: writer,
                action_id,
                kind: ActionKind::ModelAttempt,
            },
        },
    )?;
    let context = ContextDeliveryService::new(&store);
    let queued = context.compile_and_queue(
        &session,
        &QueueContextCommand {
            command_id: "fixture-context".into(),
            expected_revision: 0,
            run_id,
            action_id,
            writer_generation: writer,
            acknowledgment_capability: AcknowledgmentCapability::Unavailable,
        },
        ContextInput {
            binding: ContextBinding {
                phase: ContextPhase::Simulation,
                project_id: "synthetic-project".into(),
                conversation_id: "synthetic-conversation".into(),
                team_id: team.to_string(),
                recipient_id: "fixture-worker".into(),
                assignment_id: Some(assignment.to_string()),
                supervisor_generation: 1,
                assignment_generation: Some(1),
                account_binding_id: Some(account.to_string()),
                account_generation: Some(1),
                workspace_id: Some("synthetic-workspace".into()),
                workspace_generation: Some(writer),
                policy_revision: 1,
                approved_plan_revision: 1,
                source_revision: 0,
                evidence_watermark: 0,
                simulation: true,
            },
            authority: ContextAuthority {
                objective: "Echo this synthetic context through a fixed fixture process".into(),
                scope: vec!["Synthetic fixture only".into()],
                constraints: vec!["No provider inference".into()],
                denials: vec!["No user repositories or credentials".into()],
                skill_pins: vec![],
                artifact_pins: vec![],
                assignments: vec![],
            },
            roster: vec![ContextParticipant {
                agent_id: "fixture-worker".into(),
                parent_agent_id: Some("fixture-supervisor".into()),
                assignment_id: Some(assignment.to_string()),
                generation: 1,
                status: "prepared".into(),
                declared_task: "Echo fixture input".into(),
                last_received_watermark: 0,
                observation_coverage: "simulation".into(),
            }],
            authorized_conversation_ids: BTreeSet::from(["synthetic-conversation".into()]),
            authorized_event_ids: BTreeSet::new(),
            evidence: vec![],
        },
        &ContextOptions {
            max_bytes: 8192,
            excluded_event_ids: BTreeSet::new(),
        },
    )?;
    let input = queued.record.package.provider_input.clone();
    // /bin/sh executes only its built-in printf. The hold mode sleeps for crash testing.
    let script = if hold {
        "printf '%s' \"$1\"; /bin/sleep 60"
    } else {
        "printf '%s' \"$1\""
    };
    let command = RunnerCommand {
        program: PathBuf::from("/bin/sh"),
        arguments: vec!["-c".into(), script.into(), "fixture".into(), input.clone()],
        working_directory: workspace,
        environment: BTreeMap::new(),
    };
    let dispatch_id = Uuid::new_v4();
    let binding = RunnerBinding {
        core_instance: session.instance(),
        core_generation: session.generation(),
        run_id,
        action_id,
        dispatch_id,
        runner_instance: runner,
        scope: RunnerScope::ProjectWriter { generation: writer },
        authority_digest: format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                reserved.runs[&run_id].clone(),
                &queued.record.package,
                &command
            ))?)
        ),
    };
    let launch = RunnerLaunch {
        protocol_version: PROTOCOL_VERSION,
        binding: binding.clone(),
        command,
        policy: RunnerPolicy {
            io_mode: RunnerIoMode::TerminalCapture,
            heartbeat_timeout_ms: 1000,
            max_runtime_ms: if hold { 60_000 } else { 5000 },
            stop_grace_ms: 50,
            max_output_bytes: 8192,
        },
    };
    // Exact dispatch input is committed first. A crash after MarkDispatched is unknown, never retryable.
    store.commit("fixture.dispatch", 0, "fixture-dispatch-input", &json!({"binding":binding,"command":launch.command,"policy":launch.policy,"manifestHash":queued.record.package.manifest.content_hash,"fixture":true}),
        &[NewEvent::new("synthetic-project", "fixture.dispatch.prepared", json!({"fixture":true,"runId":run_id}))])?;
    let dispatch = ExecutionCommand {
        command_id: "fixture-dispatch".into(),
        expected_revision: execution.snapshot()?.revision,
        operation: ExecutionOperation::MarkDispatched {
            run_id,
            writer_generation: writer,
            action_id,
            dispatch_id,
        },
    };
    let admitted = execution.execute(&session, &dispatch)?;
    if admitted.duplicate {
        return Err("Historical dispatch receipt cannot launch a process".into());
    }
    let duplicate = execution.execute(&session, &dispatch)?;
    assert!(duplicate.duplicate); // deliberately exercise duplicate delivery; no second launch.
    let mut client = RunnerClient::launch(helper, launch)?;
    report(
        json!({"fixture":true,"state":"dispatched","coordinatorPid":std::process::id(),"runId":run_id,"actionId":action_id}),
    )?;
    let target = ContextDeliveryTarget {
        run_id,
        action_id,
        dispatch_id,
        runner_instance: runner,
        writer_generation: writer,
        recipient_id: "fixture-worker".into(),
        manifest_hash: queued.record.package.manifest.content_hash.clone(),
    };
    loop {
        let state = execution.snapshot()?;
        if state.core_instance != Some(session.instance())
            || state.core_generation != session.generation()
        {
            client.cancel()?;
            return Err("Fixture core was fenced".into());
        }
        match client.poll(Duration::from_millis(50))? {
            ClientPoll::Pending => {}
            ClientPoll::Started { process_id } => {
                report(json!({"state":"started","fixtureProcessId":process_id}))?
            }
            ClientPoll::Output { .. }
            | ClientPoll::InputWritten { .. }
            | ClientPoll::InputClosed { .. } => {
                return Err("Terminal capture fixture received an unexpected duplex event".into())
            }
            ClientPoll::Terminal(observed) => {
                let stdout = STANDARD.decode(&observed.output.stdout_base64)?;
                let exact_echo = observed.exit_code == Some(0)
                    && observed.output.capture_complete
                    && stdout == input.as_bytes();
                if exact_echo {
                    // Echo is actual fixture transport evidence, not provider acceptance or acknowledgment.
                    context.observe(
                        &session,
                        &ObserveContextCommand {
                            command_id: "fixture-included".into(),
                            expected_revision: 1,
                            observation: ContextDeliveryObservation::included(
                                &session,
                                target,
                                std::str::from_utf8(&stdout)?,
                                Uuid::new_v4(),
                                1,
                            ),
                        },
                    )?;
                }
                store.commit("fixture.result", 0, "fixture-result", &json!({"fixture":true,"binding":binding,"exactEcho":exact_echo,
                    "exitCode":observed.exit_code,"captureComplete":observed.output.capture_complete,"effectOutcome":"unknown"}),
                    &[NewEvent::new("synthetic-project", "fixture.process.observed", json!({"fixture":true,"exactEcho":exact_echo}))])?;
                execution.execute(
                    &session,
                    &ExecutionCommand {
                        command_id: "fixture-unknown".into(),
                        expected_revision: execution.snapshot()?.revision,
                        operation: ExecutionOperation::MarkUnknown {
                            target: ActionTarget {
                                run_id,
                                writer_generation: writer,
                                runner_instance: runner,
                                action_id,
                                dispatch_id: Some(dispatch_id),
                            },
                        },
                    },
                )?;
                let delivery = context
                    .snapshot(run_id, action_id)?
                    .ok_or("Context disappeared")?;
                report(
                    json!({"state":"observed","exactEcho":exact_echo,"contextState":delivery.record.state,
                    "contextRecoveryRequired":delivery.recovery_required,"actionState":"unknown","writerReleased":false,"inferenceCalls":0}),
                )?;
                return if exact_echo {
                    Ok(())
                } else {
                    Err("Fixture output did not match its exact input".into())
                };
            }
        }
    }
}

fn recover(directory: &Path) -> Result<()> {
    if fs::read_to_string(directory.join("fixture-marker"))? != MARKER {
        return Err("Not a dispatch fixture".into());
    }
    let store = Store::open(directory.join("fixture.db"), &KEY)?;
    let execution = ExecutionAuthority::new(&store);
    let before = execution.snapshot()?;
    let started = execution.begin_core(&format!("recover-{}", Uuid::new_v4()), before.revision)?;
    let runs: Vec<_> = started
        .receipt
        .snapshot
        .runs
        .values()
        .map(|run| json!({"runId":run.id,"leaseState":run.lease.state,"actions":run.actions}))
        .collect();
    report(
        json!({"fixture":true,"state":"recovered","coreGeneration":started.session.generation(),"runs":runs,"redispatched":false,"inferenceCalls":0}),
    )
}
fn report(value: serde_json::Value) -> Result<()> {
    println!("{value}");
    std::io::stdout().flush()?;
    Ok(())
}
