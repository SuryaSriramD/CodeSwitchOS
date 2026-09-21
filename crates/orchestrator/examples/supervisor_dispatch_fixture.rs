//! Opt-in synthetic supervisor → durable context → duplex runner integration.
//! No provider or production inference admission. This only runs fixed cat/sleep.
//! Usage: supervisor_dispatch_fixture run <helper> <empty-dir> [hold]
//!        supervisor_dispatch_fixture recover <fixture-dir>
use codeswitch_orchestrator::{context::*, context_delivery::*, execution::*};
use codeswitch_providers::ProviderKind;
use codeswitch_runner::{
    ClientPoll, OutputStream, RunnerBinding, RunnerClient, RunnerCommand, RunnerIoMode,
    RunnerLaunch, RunnerPolicy, RunnerScope, StopReason, PROTOCOL_VERSION,
};
use codeswitch_storage::{NewEvent, Store};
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

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const KEY: [u8; 32] = [78; 32]; // Public synthetic-only key. Never a user store.
const MARKER: &str = "CodeSwitchOS synthetic supervisor duplex fixture v1";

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
        _ => Err("Use run <helper> <empty-dir> [hold], or recover <fixture-dir>".into()),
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
            "Existing absolute helper and new empty absolute fixture directory required".into(),
        );
    }
    let directory = directory.canonicalize()?;
    fs::write(directory.join("fixture-marker"), MARKER)?;
    let store = Store::open(directory.join("fixture.db"), &KEY)?;
    let execution = ExecutionAuthority::new(&store);
    let session = execution.begin_core("fixture-boot", 0)?.session;
    let run_id = Uuid::new_v4();
    let action_id = Uuid::new_v4();
    let bindings = SupervisorRunBindings {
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
            runtime_version: "synthetic-cat-fixture-no-provider".into(),
            configuration_digest: "b".repeat(64),
        },
        policy_revision: 1,
        runner_instance: Uuid::new_v4(),
    };
    let registered = execution
        .execute(
            &session,
            &ExecutionCommand {
                command_id: "register-supervisor".into(),
                expected_revision: 1,
                operation: ExecutionOperation::RegisterSupervisor {
                    run_id,
                    bindings: bindings.clone(),
                },
            },
        )?
        .snapshot;
    let generation = registered.supervisor_runs[&run_id].generation;
    assert!(registered.runs.is_empty());
    assert_eq!(registered.last_writer_generation, 0);
    execute(
        &execution,
        &session,
        "prepare-supervisor",
        ExecutionOperation::PrepareSupervisorAction {
            run_id,
            generation,
            action_id,
            kind: ActionKind::ModelAttempt,
        },
    )?;
    let context = ContextDeliveryService::new(&store);
    let queued = context.compile_and_queue_supervisor(
        &session,
        &QueueSupervisorContextCommand {
            command_id: "queue-supervisor-context".into(),
            expected_revision: 0,
            run_id,
            action_id,
            run_generation: generation,
            phase: bindings.phase.clone(),
            acknowledgment_capability: AcknowledgmentCapability::Unavailable,
        },
        ContextInput {
            binding: ContextBinding {
                phase: ContextPhase::DraftPlanning { draft_revision: 0 },
                project_id: bindings.project_id.to_string(),
                conversation_id: bindings.conversation_id.to_string(),
                team_id: bindings.team_id.to_string(),
                recipient_id: bindings.supervisor_id.to_string(),
                assignment_id: None,
                supervisor_generation: 1,
                assignment_generation: None,
                account_binding_id: Some(bindings.connection.id.to_string()),
                account_generation: Some(1),
                workspace_id: None,
                workspace_generation: None,
                policy_revision: 1,
                approved_plan_revision: 0,
                source_revision: 1,
                evidence_watermark: 0,
                simulation: false,
            },
            authority: ContextAuthority {
                objective:
                    "Synthetic duplex transport fixture: echo these exact bytes; no model inference"
                        .into(),
                scope: vec!["Fixed fixture only".into()],
                constraints: vec!["Not provider qualification or execution admission".into()],
                denials: vec!["No project writer or credentials".into()],
                skill_pins: vec![],
                artifact_pins: vec![],
                assignments: vec![],
            },
            roster: vec![ContextParticipant {
                agent_id: bindings.supervisor_id.to_string(),
                parent_agent_id: None,
                assignment_id: None,
                generation: 1,
                status: "prepared".into(),
                declared_task: "Synthetic supervisor transport fixture".into(),
                last_received_watermark: 0,
                observation_coverage: "Fixed process fixture, no provider".into(),
            }],
            authorized_conversation_ids: BTreeSet::from([bindings.conversation_id.to_string()]),
            authorized_event_ids: BTreeSet::new(),
            evidence: vec![],
        },
        &ContextOptions {
            max_bytes: 8192,
            excluded_event_ids: BTreeSet::new(),
        },
    )?;
    let input = queued.record.package.provider_input.clone();
    let dispatch_id = Uuid::new_v4();
    let command = RunnerCommand {
        program: PathBuf::from(if hold { "/bin/sh" } else { "/bin/cat" }),
        arguments: if hold {
            vec!["-c".into(), "/bin/cat; /bin/sleep 60".into()]
        } else {
            vec![]
        },
        working_directory: directory.clone(),
        environment: BTreeMap::new(),
    };
    let runner_binding = RunnerBinding {
        core_instance: session.instance(),
        core_generation: session.generation(),
        run_id,
        action_id,
        dispatch_id,
        runner_instance: bindings.runner_instance,
        scope: RunnerScope::Supervisor { generation },
        authority_digest: format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(&bindings, &queued.record, &command))?)
        ),
    };
    let launch = RunnerLaunch {
        protocol_version: PROTOCOL_VERSION,
        binding: runner_binding.clone(),
        command,
        policy: RunnerPolicy {
            io_mode: RunnerIoMode::Duplex,
            heartbeat_timeout_ms: 1000,
            max_runtime_ms: if hold { 60_000 } else { 5000 },
            stop_grace_ms: 50,
            max_output_bytes: 8192,
        },
    };
    store.commit("fixture.dispatch", 0, "fixture-dispatch-input", &json!({"fixture":true,"binding":runner_binding,"command":launch.command,"policy":launch.policy,"manifestHash":queued.record.package.manifest.content_hash}), &[NewEvent::new("synthetic-supervisor", "fixture.dispatch.prepared", json!({"fixture":true,"runId":run_id}))])?;
    let dispatch_command = ExecutionCommand {
        command_id: "dispatch-supervisor".into(),
        expected_revision: execution.snapshot()?.revision,
        operation: ExecutionOperation::MarkSupervisorDispatched {
            run_id,
            generation,
            action_id,
            dispatch_id,
        },
    };
    assert!(!execution.execute(&session, &dispatch_command)?.duplicate);
    assert!(execution.execute(&session, &dispatch_command)?.duplicate);
    let mut client = RunnerClient::launch(helper, launch)?;
    let target = SupervisorContextDeliveryTarget {
        run_id,
        action_id,
        dispatch_id,
        runner_instance: bindings.runner_instance,
        run_generation: generation,
        recipient_id: bindings.supervisor_id.to_string(),
        manifest_hash: queued.record.package.manifest.content_hash.clone(),
    };
    let mut started = false;
    let mut offset = 0;
    let mut pending: Option<(u64, usize)> = None;
    let mut close_sequence = None;
    let mut closed = false;
    let mut echo = Vec::new();
    let mut included = false;
    let mut output_events = 0_u64;
    loop {
        let state = execution.snapshot()?;
        if state.core_instance != Some(session.instance())
            || state.core_generation != session.generation()
        {
            client.cancel()?;
            return Err("Fixture coordinator fenced".into());
        }
        match client.poll(Duration::from_millis(20))? {
            ClientPoll::Pending => {}
            ClientPoll::Started { process_id } => {
                started = true;
                report(
                    json!({"fixture":true,"state":"started","fixtureProcessId":process_id,"projectWriters":0}),
                )?;
            }
            ClientPoll::InputWritten {
                control_sequence,
                byte_count,
                ..
            } => {
                let (expected, length) = pending.take().ok_or("Unexpected input receipt")?;
                if control_sequence != expected || byte_count != length {
                    return Err("Input receipt mismatch".into());
                }
                offset += length;
            }
            ClientPoll::InputClosed {
                control_sequence, ..
            } => {
                if close_sequence != Some(control_sequence) || offset != input.len() {
                    return Err("Input EOF receipt mismatch".into());
                }
                closed = true;
            }
            ClientPoll::Output { stream, bytes, .. } => {
                if stream != OutputStream::Stdout
                    || echo.len().saturating_add(bytes.len()) > input.len()
                {
                    return Err("Unexpected fixture output".into());
                }
                echo.extend_from_slice(&bytes);
                output_events += 1;
            }
            ClientPoll::Terminal(observed) => {
                // Completion must not hide queued input/output observations.
                let stream_complete = observed.stream.as_ref().is_some_and(|stream| {
                    stream.complete
                        && stream.input_closed
                        && stream.input_bytes == input.len() as u64
                        && stream.stdout_bytes == input.len() as u64
                        && stream.stderr_bytes == 0
                });
                if !included
                    || !closed
                    || observed.exit_code != Some(0)
                    || observed.reason != StopReason::ProcessExited
                    || !stream_complete
                    || echo != input.as_bytes()
                {
                    return Err("Incomplete duplex supervisor fixture".into());
                }
                store.commit("fixture.result", 0, "fixture-result", &json!({"fixture":true,"terminal":observed,"exactEcho":true,"projectWriters":0}), &[NewEvent::new("synthetic-supervisor", "fixture.process.observed", json!({"fixture":true,"exactEcho":true}))])?;
                execute(
                    &execution,
                    &session,
                    "unknown-supervisor",
                    ExecutionOperation::MarkSupervisorUnknown {
                        target: SupervisorActionTarget {
                            run_id,
                            generation,
                            runner_instance: bindings.runner_instance,
                            action_id,
                            dispatch_id: Some(dispatch_id),
                        },
                    },
                )?;
                let delivery = context
                    .supervisor_snapshot(run_id, action_id)?
                    .ok_or("Missing supervisor context")?;
                report(
                    json!({"fixture":true,"state":"observed","exactEcho":true,"inputClosed":closed,"streamComplete":stream_complete,"stopReason":observed.reason,"outputEvents":output_events,"contextState":delivery.record.state,"contextRecoveryRequired":delivery.recovery_required,"actionState":"unknown","projectWriters":0,"inferenceCalls":0,"providerRun":false}),
                )?;
                return Ok(());
            }
        }
        if started && pending.is_none() && close_sequence.is_none() {
            if offset < input.len() {
                let end = (offset + 512).min(input.len());
                pending = Some((
                    client.write_input(&input.as_bytes()[offset..end])?,
                    end - offset,
                ));
            } else {
                close_sequence = Some(client.close_input()?);
            }
        }
        if !included && closed && echo == input.as_bytes() {
            context.observe_supervisor(
                &session,
                &ObserveSupervisorContextCommand {
                    command_id: "supervisor-included".into(),
                    expected_revision: 1,
                    observation: SupervisorContextDeliveryObservation::included(
                        &session,
                        target.clone(),
                        std::str::from_utf8(&echo)?,
                        Uuid::new_v4(),
                        1,
                    ),
                },
            )?;
            included = true;
            report(
                json!({"fixture":true,"state":"contextIncluded","inputBytes":input.len(),"outputEvents":output_events,"projectWriters":0,"providerAcceptance":false}),
            )?;
        }
    }
}

fn execute(
    execution: &ExecutionAuthority<'_>,
    session: &CoreSession,
    id: &str,
    operation: ExecutionOperation,
) -> Result<()> {
    execution.execute(
        session,
        &ExecutionCommand {
            command_id: id.into(),
            expected_revision: execution.snapshot()?.revision,
            operation,
        },
    )?;
    Ok(())
}

fn recover(directory: &Path) -> Result<()> {
    if fs::read_to_string(directory.join("fixture-marker"))? != MARKER {
        return Err("Not a supervisor dispatch fixture".into());
    }
    let store = Store::open(directory.join("fixture.db"), &KEY)?;
    let execution = ExecutionAuthority::new(&store);
    let started = execution.begin_core(
        &format!("recover-{}", Uuid::new_v4()),
        execution.snapshot()?.revision,
    )?;
    let context = ContextDeliveryService::new(&store);
    let mut runs = Vec::new();
    for run in started.receipt.snapshot.supervisor_runs.values() {
        let mut deliveries = Vec::new();
        for action in run.actions.values() {
            if let Some(delivery) = context.supervisor_snapshot(run.id, action.id)? {
                deliveries.push(json!({"state":delivery.record.state,"recoveryRequired":delivery.recovery_required}));
            }
        }
        runs.push(
            json!({"runId":run.id,"state":run.state,"actions":run.actions,"deliveries":deliveries}),
        );
    }
    report(
        json!({"fixture":true,"state":"recovered","supervisorRuns":runs,"projectWriters":started.receipt.snapshot.runs.len(),"lastWriterGeneration":started.receipt.snapshot.last_writer_generation,"redispatched":false,"inferenceCalls":0}),
    )
}

fn report(value: serde_json::Value) -> Result<()> {
    println!("{value}");
    std::io::stdout().flush()?;
    Ok(())
}
