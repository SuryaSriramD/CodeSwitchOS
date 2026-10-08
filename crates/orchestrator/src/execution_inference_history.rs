//! Read-only historical transition decisions. No live operation or native proof
//! is deserialized, reconstructed or executed; no filesystem observation occurs.
use super::*;

fn id(value: &Value, field: &str) -> Result<Uuid> {
    uuid(value.get(field).ok_or_else(invalid)?)
}
fn number(value: &Value, field: &str) -> Result<u64> {
    value
        .get(field)
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .ok_or_else(invalid)
}
fn run_id(operation: &Value) -> Result<Uuid> {
    for pointer in [
        "/run_id",
        "/target/runId",
        "/proof/runId",
        "/proof/target/runId",
    ] {
        if let Some(value) = operation.pointer(pointer) {
            return uuid(value);
        }
    }
    Err(invalid())
}
fn target(
    action: &ExecutionAction,
    value: &Value,
    run: Uuid,
    generation: u64,
    runner: Uuid,
    supervisor: bool,
) -> Result<()> {
    require(
        id(value, "runId")? == run
            && number(
                value,
                if supervisor {
                    "generation"
                } else {
                    "writerGeneration"
                },
            )? == generation
            && id(value, "runnerInstance")? == runner
            && id(value, "actionId")? == action.id
            && value.get("dispatchId")
                == Some(&serde_json::to_value(action.dispatch_id).map_err(persistence)?),
    )
}
fn action_result(action: &mut ExecutionAction, proof: &Value, core: u64) -> Result<()> {
    require(number(proof, "observingCoreGeneration")? == core)?;
    let evidence = id(proof, "evidenceId")?;
    let outcome = match proof.get("outcome").and_then(Value::as_str) {
        Some("succeeded") => ObservedOutcome::Succeeded,
        Some("failed") => ObservedOutcome::Failed,
        Some("notExecuted") => ObservedOutcome::NotExecuted,
        _ => return Err(invalid()),
    };
    // Existing pure action reducer only. This is never ExecutionAuthority::execute.
    record_result(action, outcome, evidence)
}
fn release_evidence(value: &Value, core: u64, supervisor: bool) -> Result<()> {
    require(number(value, "observingCoreGeneration")? == core)?;
    id(value, "runnerStoppedEvidence")?;
    id(
        value,
        if supervisor {
            "effectsReconciledEvidence"
        } else {
            "workspaceReconciledEvidence"
        },
    )?;
    Ok(())
}

pub(super) fn transition(
    before: &ExecutionSnapshot,
    after: &ExecutionSnapshot,
    operation: &Value,
) -> Result<()> {
    let kind = operation
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    let run_id = run_id(operation)?;
    if matches!(
        kind,
        "registerSupervisor"
            | "prepareSupervisorAction"
            | "markSupervisorDispatched"
            | "markSupervisorUnknown"
            | "fenceSupervisor"
            | "recordSupervisorResult"
            | "reconcileSupervisor"
    ) {
        supervisor(before, after, run_id, operation, kind)
    } else {
        worker(before, after, run_id, operation, kind)
    }
}
fn worker(
    before: &ExecutionSnapshot,
    after: &ExecutionSnapshot,
    run_id: Uuid,
    operation: &Value,
    kind: &str,
) -> Result<()> {
    let new = after.runs.get(&run_id).ok_or_else(invalid)?;
    if kind == "reserveWriter" {
        validate_bindings(&new.bindings)?;
        require(
            !before.runs.contains_key(&run_id)
                && new.id == run_id
                && new.actions.is_empty()
                && new.release_evidence.is_none()
                && new.lease.state == LeaseState::Held
                && new.lease.admitted_core_generation == after.core_generation
                && operation.get("bindings")
                    == Some(&serde_json::to_value(&new.bindings).map_err(persistence)?)
                && !new.bindings.assignment_id.is_nil()
                && new.bindings.assignment_generation > 0
                && !new.bindings.runner_instance.is_nil(),
        )?;
        return Ok(());
    }
    let mut expected = before.runs.get(&run_id).ok_or_else(invalid)?.clone();
    match kind {
        "prepareAction" | "markDispatched" => {
            require(
                expected.lease.state == LeaseState::Held
                    && expected.lease.admitted_core_generation == before.core_generation
                    && number(operation, "writer_generation")? == expected.lease.generation,
            )?;
            let action = id(operation, "action_id")?;
            if kind == "prepareAction" {
                let action_kind: ActionKind = canonical(&operation["kind"])?;
                prepare_action(&mut expected.actions, action, action_kind)?;
            } else {
                let dispatch = id(operation, "dispatch_id")?;
                ensure_dispatch_unused(before, dispatch)?;
                dispatch_action(&mut expected.actions, action, dispatch)?;
            }
        }
        "markUnknown" | "recordResult" => {
            require(expected.lease.state != LeaseState::Released)?;
            let value = if kind == "markUnknown" {
                &operation["target"]
            } else {
                &operation["proof"]["target"]
            };
            let action = expected
                .actions
                .get_mut(&id(value, "actionId")?)
                .ok_or_else(invalid)?;
            target(
                action,
                value,
                run_id,
                expected.lease.generation,
                expected.bindings.runner_instance,
                false,
            )?;
            if kind == "markUnknown" {
                require(action.state == ExecutionActionState::Dispatched)?;
                action.state = ExecutionActionState::Unknown;
            } else {
                action_result(action, &operation["proof"], before.core_generation)?;
            }
        }
        "reconcileAndRelease" => {
            let proof = &operation["proof"];
            require(
                expected.lease.state != LeaseState::Released
                    && expected.actions.values().all(|a| a.state.terminal())
                    && number(proof, "writerGeneration")? == expected.lease.generation
                    && id(proof, "runnerInstance")? == expected.bindings.runner_instance
                    && proof.get("scope")
                        == Some(&serde_json::to_value(&expected.lease.scope).map_err(persistence)?),
            )?;
            release_evidence(&proof["evidence"], before.core_generation, false)?;
            require(
                serde_json::to_value(&new.release_evidence).map_err(persistence)?
                    == proof["evidence"],
            )?;
            expected.lease.state = LeaseState::Released;
            expected.release_evidence = new.release_evidence.clone();
        }
        _ => return Err(invalid()),
    }
    require(expected == *new)
}
fn supervisor(
    before: &ExecutionSnapshot,
    after: &ExecutionSnapshot,
    run_id: Uuid,
    operation: &Value,
    kind: &str,
) -> Result<()> {
    let new = after.supervisor_runs.get(&run_id).ok_or_else(invalid)?;
    if kind == "registerSupervisor" {
        validate_supervisor_bindings(&new.bindings)?;
        require(
            !before.supervisor_runs.contains_key(&run_id)
                && new.id == run_id
                && new.actions.is_empty()
                && new.close_evidence.is_none()
                && new.state == SupervisorRunState::Active
                && new.admitted_core_generation == after.core_generation
                && operation.get("bindings")
                    == Some(&serde_json::to_value(&new.bindings).map_err(persistence)?)
                && !new.bindings.project_id.is_nil()
                && !new.bindings.conversation_id.is_nil()
                && !new.bindings.team_id.is_nil()
                && !new.bindings.runner_instance.is_nil(),
        )?;
        return Ok(());
    }
    let mut expected = before
        .supervisor_runs
        .get(&run_id)
        .ok_or_else(invalid)?
        .clone();
    match kind {
        "prepareSupervisorAction" | "markSupervisorDispatched" => {
            require(
                expected.state == SupervisorRunState::Active
                    && expected.admitted_core_generation == before.core_generation
                    && number(operation, "generation")? == expected.generation,
            )?;
            let action = id(operation, "action_id")?;
            if kind == "prepareSupervisorAction" {
                let action_kind: ActionKind = canonical(&operation["kind"])?;
                require(action_kind == ActionKind::ModelAttempt)?;
                prepare_action(&mut expected.actions, action, action_kind)?;
            } else {
                let dispatch = id(operation, "dispatch_id")?;
                ensure_dispatch_unused(before, dispatch)?;
                dispatch_action(&mut expected.actions, action, dispatch)?;
            }
        }
        "markSupervisorUnknown" | "recordSupervisorResult" => {
            require(expected.state != SupervisorRunState::Closed)?;
            let value = if kind == "markSupervisorUnknown" {
                &operation["target"]
            } else {
                &operation["proof"]["target"]
            };
            let action = expected
                .actions
                .get_mut(&id(value, "actionId")?)
                .ok_or_else(invalid)?;
            target(
                action,
                value,
                run_id,
                expected.generation,
                expected.bindings.runner_instance,
                true,
            )?;
            if kind == "markSupervisorUnknown" {
                require(action.state == ExecutionActionState::Dispatched)?;
                action.state = ExecutionActionState::Unknown;
            } else {
                action_result(action, &operation["proof"], before.core_generation)?;
            }
        }
        "fenceSupervisor" => {
            require(
                number(operation, "generation")? == expected.generation
                    && id(operation, "runner_instance")? == expected.bindings.runner_instance
                    && expected.admitted_core_generation == before.core_generation
                    && expected.state != SupervisorRunState::Closed,
            )?;
            expected.state = SupervisorRunState::ReconciliationRequired;
            for action in expected.actions.values_mut() {
                if action.state == ExecutionActionState::Dispatched {
                    action.state = ExecutionActionState::Unknown;
                }
            }
        }
        "reconcileSupervisor" => {
            let proof = &operation["proof"];
            require(
                expected.state != SupervisorRunState::Closed
                    && expected.actions.values().all(|a| a.state.terminal())
                    && number(proof, "generation")? == expected.generation
                    && id(proof, "runnerInstance")? == expected.bindings.runner_instance,
            )?;
            release_evidence(&proof["evidence"], before.core_generation, true)?;
            require(
                serde_json::to_value(&new.close_evidence).map_err(persistence)?
                    == proof["evidence"],
            )?;
            expected.state = SupervisorRunState::Closed;
            expected.close_evidence = new.close_evidence.clone();
        }
        _ => return Err(invalid()),
    }
    require(expected == *new)
}
