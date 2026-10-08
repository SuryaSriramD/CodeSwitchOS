//! Pure interpretation of storage-captured history. Nothing here constructs a
//! live command, runner proof, Core session, filesystem observation or lease.
//! Worker/supervisor settlement and other domain ledgers remain separate checks.
use super::*;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Producer {
    Core,
    Worker,
    Supervisor,
    Admission,
    DirectChat,
    SourceControl,
    Check,
    Application,
    Unchanged,
}

/// A borrowed adapter view, constructed only from the Store's sealed capture.
/// Unit fixtures below exercise decisions, not the authenticity of this view.
pub(super) struct Original<'a> {
    pub key: &'a str,
    pub command: &'a str,
    pub revision: u64,
    pub value: &'a Value,
    pub events: &'a [Event<'a>],
}
pub(super) struct Event<'a> {
    pub project: &'a str,
    pub kind: &'a str,
    pub schema: i64,
    pub payload: &'a Value,
}

pub(super) fn decode(
    projection: Option<&codeswitch_storage::Projection>,
) -> Result<ExecutionSnapshot> {
    let Some(projection) = projection else {
        return Ok(ExecutionSnapshot::default());
    };
    let stored: StoredExecution =
        serde_json::from_value(projection.value.clone()).map_err(persistence)?;
    // This digest is the producer's historical field. Its hex shape is checked
    // here, but only Store's exact P/Q/source binding authenticates these bytes.
    // It is not recomputed as a native request proof or used to mint authority.
    require(
        stored.snapshot.revision == projection.revision
            && projection.revision > 0
            && hex_digest(&stored.digest)
            && serde_json::to_value(&stored).map_err(persistence)? == projection.value,
    )?;
    let state = stored.snapshot;
    require(state.core_generation > 0 && state.core_instance.is_some_and(|id| !id.is_nil()))?;
    Ok(state)
}

pub(super) fn step(
    before: &ExecutionSnapshot,
    after: &ExecutionSnapshot,
    original: &Original<'_>,
    changed: bool,
) -> Result<Producer> {
    require(original.revision > 0 && original.events.iter().all(|event| event.schema == 1))?;
    if !changed {
        require(before == after)?;
        return Ok(Producer::Unchanged);
    }
    require(after.revision == before.revision.checked_add(1).ok_or_else(invalid)?)?;
    if original.key == KEY {
        require(original.revision == after.revision && original.events.len() == 1)?;
        let event = only_event(original, EVENTS, "executionAuthorityChanged")?;
        if event.get("type").and_then(Value::as_str) == Some("coreStarted") {
            return core_start(before, after, event);
        }
        let operation = operation_event(event, after)?;
        return execution_partition(before, after, operation, false);
    }
    require(
        before.core_instance == after.core_instance
            && before.core_generation == after.core_generation
            && before.core_generation > 0,
    )?;
    if original.key == "execution.admission.v1" {
        let event = only_event(original, EVENTS, "executionAuthorityChanged")?;
        let operation = operation_event(event, after)?;
        execution_partition(before, after, operation, true)?;
        return Ok(Producer::Admission);
    }
    if let Some(id) = family_id(original.key, "direct.chat.writer.v1.")? {
        require(
            original.command == format!("direct-chat-writer:{id}:{}", original.revision)
                && original.value.get("revision").and_then(Value::as_u64)
                    == Some(original.revision)
                && original.value.get("run")
                    == Some(
                        &serde_json::to_value(after.direct_chat_runs.get(&id).ok_or_else(invalid)?)
                            .map_err(persistence)?,
                    ),
        )?;
        match original.revision {
            1 => require(
                original.events.len() == 1
                    && only_event(
                        original,
                        "application:direct-chat-reservations",
                        "directChatWriterReserved",
                    )? == original.value.get("run").ok_or_else(invalid)?,
            )?,
            2 => require(original.events.is_empty())?,
            _ => return Err(invalid()),
        }
        partition(before, after, id, Producer::DirectChat)?;
        return Ok(Producer::DirectChat);
    }
    if let Some(id) = family_id(original.key, "source.control.operation.v1.")? {
        require(
            original.command == format!("scm:{id}:{}", original.revision)
                && original.value.get("revision").and_then(Value::as_u64)
                    == Some(original.revision)
                && original.value.get("commandId").and_then(Value::as_str)
                    == Some(original.command)
                && original
                    .value
                    .pointer("/view/requestId")
                    .and_then(Value::as_str)
                    == Some(id.to_string().as_str())
                && original.value.get("owner").is_some_and(|v| !v.is_null()),
        )?;
        let project = after
            .scm_runs
            .get(&id)
            .ok_or_else(invalid)?
            .project_id
            .to_string();
        require(original.events.len() == 1)?;
        require(
            only_event(original, &project, "sourceControlOperation")?
                == original.value.get("view").ok_or_else(invalid)?,
        )?;
        partition(before, after, id, Producer::SourceControl)?;
        return Ok(Producer::SourceControl);
    }
    if let Some(id) = family_id(original.key, "integration.check.batch.v1.")? {
        require(
            original.command == format!("integration-check:{id}:{:03}", original.revision)
                && original.value.get("revision").and_then(Value::as_u64)
                    == Some(original.revision),
        )?;
        let event = original
            .events
            .iter()
            .filter(|event| event.kind == "integrationCheckReservation")
            .collect::<Vec<_>>();
        require(
            event.len() == 1
                && event[0].project == format!("integration-check:{id}")
                && event[0].payload
                    == &serde_json::to_value(after.check_runs.get(&id).ok_or_else(invalid)?)
                        .map_err(persistence)?,
        )?;
        require(
            original.events.len() == (if original.revision == 1 { 3 } else { 2 })
                && only_event(
                    original,
                    &format!("integration-check:{id}"),
                    "integrationCheckProgress",
                )? == original.value,
        )?;
        if original.revision == 1 {
            require(
                only_event(
                    original,
                    "application:check-reservations",
                    "localCheckReserved",
                )? == event[0].payload,
            )?;
        }
        partition(before, after, id, Producer::Check)?;
        return Ok(Producer::Check);
    }
    let application = family_id(original.key, "application.journal.v1.")?;
    if application.is_some() || original.key == "application.execution.stop.v1" {
        if let Some(id) = application {
            require(
                original.command == format!("application-journal:{id}:{:09}", original.revision),
            )?;
        } else {
            let suffix = original
                .command
                .strip_prefix("application-stop:")
                .ok_or_else(invalid)?;
            canonical_uuid(suffix)?;
        }
        let event = only_event(original, EVENTS, "applicationExecutionAuthorityChanged")?;
        require(
            event.get("coreGeneration").and_then(Value::as_u64) == Some(after.core_generation)
                && event.pointer("/source/key").and_then(Value::as_str) == Some(original.key)
                && event.pointer("/source/commandId").and_then(Value::as_str)
                    == Some(original.command)
                && event.pointer("/source/revision").and_then(Value::as_u64)
                    == Some(original.revision),
        )?;
        if let Some(id) = application {
            partition(before, after, id, Producer::Application)?;
        } else {
            // Stop can fence several application owners. It must not change a
            // different resource family or allocate another writer generation.
            let mut expected = before.clone();
            expected.revision = after.revision;
            expected.application_runs = after.application_runs.clone();
            require(
                expected == *after
                    && before
                        .application_runs
                        .keys()
                        .eq(after.application_runs.keys()),
            )?;
        }
        return Ok(Producer::Application);
    }
    Err(invalid())
}

fn core_start(
    before: &ExecutionSnapshot,
    after: &ExecutionSnapshot,
    event: &Value,
) -> Result<Producer> {
    require(
        after.core_generation == before.core_generation.checked_add(1).ok_or_else(invalid)?
            && after.core_instance.is_some_and(|id| !id.is_nil())
            && after.core_instance != before.core_instance
            && *event
                == serde_json::json!({"type":"coreStarted","coreGeneration":after.core_generation,"coreInstance":after.core_instance}),
    )?;
    let mut expected = before.clone();
    expected.revision = after.revision;
    expected.core_generation = after.core_generation;
    expected.core_instance = after.core_instance;
    for run in expected
        .runs
        .values_mut()
        .filter(|run| run.lease.state != LeaseState::Released)
    {
        run.lease.state = LeaseState::ReconciliationRequired;
        for action in run
            .actions
            .values_mut()
            .filter(|action| action.state == ExecutionActionState::Dispatched)
        {
            action.state = ExecutionActionState::Unknown;
        }
    }
    for run in expected
        .check_runs
        .values_mut()
        .filter(|run| run.lease.state != LeaseState::Released)
    {
        run.lease.state = LeaseState::ReconciliationRequired;
        run.unknown = true;
    }
    application::fence_restart(&mut expected);
    scm::fence_restart(&mut expected);
    direct_chat::fence_restart(&mut expected);
    for run in expected
        .supervisor_runs
        .values_mut()
        .filter(|run| run.state != SupervisorRunState::Closed)
    {
        run.state = SupervisorRunState::ReconciliationRequired;
        for action in run
            .actions
            .values_mut()
            .filter(|action| action.state == ExecutionActionState::Dispatched)
        {
            action.state = ExecutionActionState::Unknown;
        }
    }
    require(expected == *after)?;
    Ok(Producer::Core)
}

fn operation_event<'a>(event: &'a Value, state: &ExecutionSnapshot) -> Result<&'a Value> {
    require(
        exact_fields(event, &["coreGeneration", "operation"])
            && event.get("coreGeneration").and_then(Value::as_u64) == Some(state.core_generation),
    )?;
    event.get("operation").ok_or_else(invalid)
}

fn execution_partition(
    before: &ExecutionSnapshot,
    after: &ExecutionSnapshot,
    operation: &Value,
    admission: bool,
) -> Result<Producer> {
    require(
        before.core_instance == after.core_instance
            && before.core_generation == after.core_generation
            && before.core_generation > 0,
    )?;
    let kind = operation
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    if admission {
        require(matches!(
            kind,
            "markDispatched" | "markSupervisorDispatched"
        ))?;
    }
    let (producer, run, fields): (Producer, &str, &[&str]) = match kind {
        "reserveWriter" => (
            Producer::Worker,
            "/run_id",
            &["type", "run_id", "root", "bindings"],
        ),
        "prepareAction" => (
            Producer::Worker,
            "/run_id",
            &["type", "run_id", "writer_generation", "action_id", "kind"],
        ),
        "markDispatched" => (
            Producer::Worker,
            "/run_id",
            &[
                "type",
                "run_id",
                "writer_generation",
                "action_id",
                "dispatch_id",
            ],
        ),
        "markUnknown" => (Producer::Worker, "/target/runId", &["type", "target"]),
        "recordResult" => (Producer::Worker, "/proof/target/runId", &["type", "proof"]),
        "reconcileAndRelease" => (Producer::Worker, "/proof/runId", &["type", "proof"]),
        "registerSupervisor" => (
            Producer::Supervisor,
            "/run_id",
            &["type", "run_id", "bindings"],
        ),
        "prepareSupervisorAction" => (
            Producer::Supervisor,
            "/run_id",
            &["type", "run_id", "generation", "action_id", "kind"],
        ),
        "markSupervisorDispatched" => (
            Producer::Supervisor,
            "/run_id",
            &["type", "run_id", "generation", "action_id", "dispatch_id"],
        ),
        "markSupervisorUnknown" => (Producer::Supervisor, "/target/runId", &["type", "target"]),
        "fenceSupervisor" => (
            Producer::Supervisor,
            "/run_id",
            &["type", "run_id", "generation", "runner_instance"],
        ),
        "recordSupervisorResult" => (
            Producer::Supervisor,
            "/proof/target/runId",
            &["type", "proof"],
        ),
        "reconcileSupervisor" => (Producer::Supervisor, "/proof/runId", &["type", "proof"]),
        _ => return Err(invalid()),
    };
    require(exact_fields(operation, fields))?;
    operation_shape(operation, kind)?;
    let id = canonical_uuid(
        operation
            .pointer(run)
            .and_then(Value::as_str)
            .ok_or_else(invalid)?,
    )?;
    partition(before, after, id, producer)?;
    Ok(producer)
}

fn partition(
    before: &ExecutionSnapshot,
    after: &ExecutionSnapshot,
    id: Uuid,
    producer: Producer,
) -> Result<()> {
    // Exact native membership/immutable provenance is separate from action
    // settlement. A control event cannot substitute another original runner,
    // workspace scope, assignment or supervisor binding.
    if producer == Producer::Worker {
        let new = after.runs.get(&id).ok_or_else(invalid)?;
        require(new.id == id)?;
        if let Some(old) = before.runs.get(&id) {
            require(
                old.id == new.id
                    && old.bindings == new.bindings
                    && old.lease.generation == new.lease.generation
                    && old.lease.admitted_core_generation == new.lease.admitted_core_generation
                    && old.lease.scope == new.lease.scope,
            )?;
        }
    } else if producer == Producer::Supervisor {
        let new = after.supervisor_runs.get(&id).ok_or_else(invalid)?;
        require(new.id == id)?;
        if let Some(old) = before.supervisor_runs.get(&id) {
            require(
                old.id == new.id
                    && old.bindings == new.bindings
                    && old.generation == new.generation
                    && old.admitted_core_generation == new.admitted_core_generation,
            )?;
        }
    }
    let mut expected = before.clone();
    expected.revision = after.revision;
    let inserted = match producer {
        Producer::Worker => replace(&mut expected.runs, &after.runs, id)?,
        Producer::Supervisor => replace(&mut expected.supervisor_runs, &after.supervisor_runs, id)?,
        Producer::DirectChat => {
            replace(&mut expected.direct_chat_runs, &after.direct_chat_runs, id)?
        }
        Producer::SourceControl => replace(&mut expected.scm_runs, &after.scm_runs, id)?,
        Producer::Check => replace(&mut expected.check_runs, &after.check_runs, id)?,
        Producer::Application => {
            replace(&mut expected.application_runs, &after.application_runs, id)?
        }
        _ => return Err(invalid()),
    };
    if inserted {
        require(
            !before.runs.contains_key(&id)
                && !before.supervisor_runs.contains_key(&id)
                && !before.direct_chat_runs.contains_key(&id)
                && !before.scm_runs.contains_key(&id)
                && !before.check_runs.contains_key(&id)
                && !before.application_runs.contains_key(&id),
        )?;
        if producer == Producer::Supervisor {
            expected.last_supervisor_run_generation = before
                .last_supervisor_run_generation
                .checked_add(1)
                .ok_or_else(invalid)?;
            let run = after.supervisor_runs.get(&id).ok_or_else(invalid)?;
            require(
                run.generation == expected.last_supervisor_run_generation
                    && run.admitted_core_generation == after.core_generation,
            )?;
        } else {
            expected.last_writer_generation = before
                .last_writer_generation
                .checked_add(1)
                .ok_or_else(invalid)?;
            let leases: Vec<&DurableWriterLease> = match producer {
                Producer::Worker => vec![&after.runs.get(&id).ok_or_else(invalid)?.lease],
                Producer::DirectChat => after
                    .direct_chat_runs
                    .get(&id)
                    .ok_or_else(invalid)?
                    .leases
                    .iter()
                    .collect(),
                Producer::SourceControl => after
                    .scm_runs
                    .get(&id)
                    .ok_or_else(invalid)?
                    .leases
                    .iter()
                    .collect(),
                Producer::Check => vec![&after.check_runs.get(&id).ok_or_else(invalid)?.lease],
                Producer::Application => {
                    vec![&after.application_runs.get(&id).ok_or_else(invalid)?.lease]
                }
                _ => return Err(invalid()),
            };
            require(
                !leases.is_empty()
                    && leases.iter().all(|lease| {
                        lease.generation == expected.last_writer_generation
                            && lease.admitted_core_generation == after.core_generation
                            && lease.state == LeaseState::Held
                    }),
            )?;
        }
    }
    require(expected == *after)
}

fn operation_shape(operation: &Value, kind: &str) -> Result<()> {
    // This checks only the historical schema. Do not deserialize any live
    // ExecutionOperation or runner observation/proof type here.
    match kind {
        "reserveWriter" => {
            canonical::<RunBindings>(&operation["bindings"])?;
            require(
                operation["root"]
                    .as_str()
                    .is_some_and(|path| Path::new(path).is_absolute()),
            )?;
        }
        "registerSupervisor" => {
            canonical::<SupervisorRunBindings>(&operation["bindings"])?;
        }
        "prepareAction" | "prepareSupervisorAction" => {
            positive(
                operation,
                if kind == "prepareAction" {
                    "writer_generation"
                } else {
                    "generation"
                },
            )?;
            uuid_field(operation, "action_id")?;
            canonical::<ActionKind>(&operation["kind"])?;
        }
        "markDispatched" | "markSupervisorDispatched" => {
            positive(
                operation,
                if kind == "markDispatched" {
                    "writer_generation"
                } else {
                    "generation"
                },
            )?;
            uuid_field(operation, "action_id")?;
            uuid_field(operation, "dispatch_id")?;
        }
        "fenceSupervisor" => {
            positive(operation, "generation")?;
            uuid_field(operation, "runner_instance")?;
        }
        "markUnknown" | "markSupervisorUnknown" => {
            target_shape(&operation["target"], kind == "markSupervisorUnknown")?
        }
        "recordResult" | "recordSupervisorResult" => {
            let proof = &operation["proof"];
            require(exact_fields(
                proof,
                &["target", "outcome", "evidenceId", "observingCoreGeneration"],
            ))?;
            target_shape(&proof["target"], kind == "recordSupervisorResult")?;
            require(matches!(
                proof["outcome"].as_str(),
                Some("succeeded" | "failed" | "notExecuted")
            ))?;
            uuid_field(proof, "evidenceId")?;
            positive(proof, "observingCoreGeneration")?;
        }
        "reconcileAndRelease" | "reconcileSupervisor" => {
            let supervisor = kind == "reconcileSupervisor";
            let proof = &operation["proof"];
            let fields: &[&str] = if supervisor {
                &["runId", "generation", "runnerInstance", "evidence"]
            } else {
                &[
                    "runId",
                    "writerGeneration",
                    "runnerInstance",
                    "scope",
                    "evidence",
                ]
            };
            require(exact_fields(proof, fields))?;
            uuid_field(proof, "runId")?;
            uuid_field(proof, "runnerInstance")?;
            positive(
                proof,
                if supervisor {
                    "generation"
                } else {
                    "writerGeneration"
                },
            )?;
            let evidence = &proof["evidence"];
            let reconciled = if supervisor {
                "effectsReconciledEvidence"
            } else {
                "workspaceReconciledEvidence"
            };
            require(exact_fields(
                evidence,
                &[
                    "runnerStoppedEvidence",
                    reconciled,
                    "observingCoreGeneration",
                ],
            ))?;
            uuid_field(evidence, "runnerStoppedEvidence")?;
            uuid_field(evidence, reconciled)?;
            positive(evidence, "observingCoreGeneration")?;
            if !supervisor {
                canonical::<PhysicalScope>(&proof["scope"])?;
            }
        }
        _ => return Err(invalid()),
    }
    Ok(())
}
fn target_shape(target: &Value, supervisor: bool) -> Result<()> {
    let generation = if supervisor {
        "generation"
    } else {
        "writerGeneration"
    };
    require(exact_fields(
        target,
        &[
            "runId",
            generation,
            "runnerInstance",
            "actionId",
            "dispatchId",
        ],
    ))?;
    for key in ["runId", "runnerInstance", "actionId"] {
        uuid_field(target, key)?;
    }
    positive(target, generation)?;
    if !target["dispatchId"].is_null() {
        uuid_field(target, "dispatchId")?;
    }
    Ok(())
}
fn positive(value: &Value, key: &str) -> Result<()> {
    require(value[key].as_u64().is_some_and(|value| value > 0))
}
fn uuid_field(value: &Value, key: &str) -> Result<Uuid> {
    canonical_uuid(value[key].as_str().ok_or_else(invalid)?)
}
fn canonical<T: serde::de::DeserializeOwned + Serialize>(value: &Value) -> Result<()> {
    let decoded: T = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    require(serde_json::to_value(decoded).map_err(persistence)? == *value)
}

fn replace<T: Clone>(
    target: &mut BTreeMap<Uuid, T>,
    source: &BTreeMap<Uuid, T>,
    id: Uuid,
) -> Result<bool> {
    let inserted = !target.contains_key(&id);
    target.insert(id, source.get(&id).ok_or_else(invalid)?.clone());
    Ok(inserted)
}
fn only_event<'a>(original: &'a Original<'_>, project: &str, kind: &str) -> Result<&'a Value> {
    let mut matching = original
        .events
        .iter()
        .filter(|event| event.project == project && event.kind == kind);
    let event = matching.next().ok_or_else(invalid)?;
    require(matching.next().is_none())?;
    Ok(event.payload)
}
fn family_id(key: &str, prefix: &str) -> Result<Option<Uuid>> {
    key.strip_prefix(prefix).map(canonical_uuid).transpose()
}
fn canonical_uuid(value: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(value).map_err(|_| invalid())?;
    require(!id.is_nil() && id.to_string() == value)?;
    Ok(id)
}
fn exact_fields(value: &Value, fields: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == fields.len() && fields.iter().all(|field| object.contains_key(*field))
    })
}
fn require(condition: bool) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(invalid())
    }
}
fn invalid() -> Error {
    Error::Permission(
        "Shared execution history is incomplete or does not match its original native producer."
            .into(),
    )
}

#[cfg(test)]
#[path = "execution_continuity_native_tests.rs"]
mod tests;
