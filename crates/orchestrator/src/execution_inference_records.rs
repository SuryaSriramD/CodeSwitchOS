//! Fixed native preparation/observation joins. Historical data never recreates
//! a transport, launch configuration, prepared request, frame or native proof.
use super::*;
type Families<'a> = BTreeMap<String, Vec<&'a ExecutionContinuityOriginal>>;
fn exact_id(key: &str, prefix: &str) -> Result<Uuid> {
    uuid(&Value::String(
        key.strip_prefix(prefix).ok_or_else(invalid)?.into(),
    ))
}
fn first_sequence(original: &ExecutionContinuityOriginal) -> Result<u64> {
    original
        .events()
        .first()
        .map(|e| e.sequence)
        .filter(|v| *v > 0)
        .ok_or_else(invalid)
}
#[allow(clippy::too_many_arguments)]
pub(super) fn family(
    key: &str,
    originals: &[&ExecutionContinuityOriginal],
    families: &Families<'_>,
    execution: &ExecutionSnapshot,
    admissions: &BTreeMap<Uuid, AdmissionOrigin>,
    heads: &mut BTreeMap<String, Projection>,
    runs: &mut BTreeSet<Uuid>,
) -> Result<()> {
    let original = *originals.first().ok_or_else(invalid)?;
    if key.starts_with("worker.request.v1.") {
        let id = exact_id(key, "worker.request.v1.")?;
        require(originals.len() <= 2)?;
        let first: crate::worker_request::Record = canonical(original.projection())?;
        let run = execution.runs.get(&first.view.run_id).ok_or_else(invalid)?;
        require(
            first.revision == 1
                && first.command.job_id == id
                && first.view.job_id == id
                && first.core_generation == run.lease.admitted_core_generation
                && first.bindings == run.bindings
                && first.view.writer_generation == run.lease.generation
                && first.view.runner_instance == run.bindings.runner_instance
                && first.view.assignment_id == run.bindings.assignment_id
                && first.view.assignment_generation == run.bindings.assignment_generation
                && !first.view.project_id.is_nil()
                && !first.view.conversation_id.is_nil()
                && !first.core_instance.is_nil()
                && first.view.context_hash.is_empty()
                && !first.view.execution_available,
        )?;
        for (index, record) in originals.iter().enumerate() {
            let current: crate::worker_request::Record = canonical(record.projection())?;
            let mut expected = first.clone();
            expected.revision = index as u64 + 1;
            if index == 1 {
                require(hex_digest(&current.view.context_hash))?;
                expected.view.context_hash = current.view.context_hash.clone();
            }
            require(
                record.command_id()
                    == format!(
                        "worker-request-{id}-{}",
                        if index == 0 { "intent" } else { "ready" }
                    )
                    && serde_json::to_value(expected).map_err(persistence)? == *record.projection(),
            )?;
            event(
                record,
                &first.view.project_id.to_string(),
                "assignmentWorkerPrepared",
                record.projection(),
            )?;
        }
        let locator = format!(
            "worker.request.command.v1.{:x}",
            Sha256::digest(first.command.command_id.as_bytes())
        );
        require(
            heads
                .insert(
                    locator,
                    Projection {
                        revision: 1,
                        value: serde_json::to_value(&first.command).map_err(persistence)?,
                    },
                )
                .is_none(),
        )?;
        runs.insert(run.id);
        for admitted in admissions
            .values()
            .filter(|a| a.attempt.subject.run_id() == run.id)
        {
            let a = &admitted.attempt;
            require(
                a.subject
                    == (AdmissionSubject::Worker {
                        run_id: run.id,
                        action_id: first.view.action_id,
                        generation: first.view.writer_generation,
                    })
                    && a.project_id == first.view.project_id
                    && a.conversation_id == first.view.conversation_id
                    && a.profile_id == first.view.profile_id
                    && a.dispatch_id == first.view.dispatch_id
                    && a.core_instance == first.core_instance
                    && admitted.event_sequence > first_sequence(original)?,
            )?;
        }
        return Ok(());
    }
    if key.starts_with("supervisor.request.v1.") {
        let id = exact_id(key, "supervisor.request.v1.")?;
        require(originals.len() <= 2)?;
        let first: crate::supervisor_request::Record = canonical(original.projection())?;
        let run = execution
            .supervisor_runs
            .get(&first.view.run_id)
            .ok_or_else(invalid)?;
        require(
            first.revision == 1
                && first.view.request_id == id
                && first.core_generation == run.admitted_core_generation
                && first.bindings == run.bindings
                && first.view.run_generation == run.generation
                && first.view.runner_instance == run.bindings.runner_instance
                && first.view.project_id == run.bindings.project_id
                && first.view.team_id == run.bindings.team_id
                && !first.core_instance.is_nil()
                && first.view.context_hash.is_empty()
                && !first.view.execution_available,
        )?;
        for (index, record) in originals.iter().enumerate() {
            let current: crate::supervisor_request::Record = canonical(record.projection())?;
            let mut expected = first.clone();
            expected.revision = index as u64 + 1;
            if index == 1 {
                require(hex_digest(&current.view.context_hash))?;
                expected.view.context_hash = current.view.context_hash.clone();
            }
            require(
                record.command_id()
                    == format!(
                        "supervisor:{id}:{}",
                        if index == 0 { "intent" } else { "prepared" }
                    )
                    && serde_json::to_value(expected).map_err(persistence)? == *record.projection(),
            )?;
            event(
                record,
                &first.view.project_id.to_string(),
                "supervisorRequestPrepared",
                record.projection(),
            )?;
        }
        runs.insert(run.id);
        for admitted in admissions
            .values()
            .filter(|a| a.attempt.subject.run_id() == run.id)
        {
            let a = &admitted.attempt;
            require(
                a.subject
                    == (AdmissionSubject::Supervisor {
                        run_id: run.id,
                        action_id: first.view.action_id,
                        generation: first.view.run_generation,
                    })
                    && a.project_id == first.view.project_id
                    && a.profile_id == first.view.profile_id
                    && a.dispatch_id == first.view.dispatch_id
                    && a.core_instance == first.core_instance
                    && admitted.event_sequence > first_sequence(original)?,
            )?;
        }
        return Ok(());
    }
    if key.starts_with("native.worker.setup.v1:") {
        return worker_setup(key, originals, execution, runs);
    }
    if key.starts_with("native.dispatch.v1.") {
        return dispatch(key, originals, execution, admissions, runs);
    }
    let (prefix, setup) = if key.starts_with("supervisor.native.setup.v1.") {
        ("supervisor.native.setup.v1.", true)
    } else {
        ("supervisor.native.evidence.v1.", false)
    };
    let id = exact_id(key, prefix)?;
    let request = families
        .get(&format!("supervisor.request.v1.{id}"))
        .and_then(|v| v.first())
        .ok_or_else(invalid)?;
    let prepared: crate::supervisor_request::Record = canonical(request.projection())?;
    let run = execution
        .supervisor_runs
        .get(&prepared.view.run_id)
        .ok_or_else(invalid)?;
    require(
        first_sequence(request)? < first_sequence(original)?
            && (if setup {
                originals.len() == 1
            } else {
                originals.len() <= 1024
            }),
    )?;
    for (index, original) in originals.iter().enumerate() {
        let value = original.projection();
        require(
            value.get("requestId") == Some(&json!(id))
                && value.get("coreInstance") == Some(&json!(prepared.core_instance))
                && value.get("coreGeneration") == Some(&json!(prepared.core_generation)),
        )?;
        if setup {
            require(
                original.command_id() == format!("supervisor:{id}:setup")
                    && value.get("stage") == Some(&json!("setupIntent"))
                    && value.get("spawnObserved") == Some(&json!(false))
                    && value
                        .get("launchDigest")
                        .and_then(Value::as_str)
                        .is_some_and(hex_digest)
                    && value.as_object().is_some_and(|m| m.len() == 6),
            )?;
            event(
                original,
                &prepared.view.project_id.to_string(),
                "supervisorSetupIntent",
                value,
            )?;
        } else {
            require(
                original.command_id() == format!("supervisor:{id}:observation{}", index + 1)
                    && value.get("ordinal") == Some(&json!(index + 1))
                    && value.get("event").is_some_and(Value::is_object)
                    && value.as_object().is_some_and(|m| {
                        m.len() == 5
                            || (m.len() == 6
                                && value.get("outputDigest")
                                    == value.pointer("/event/data/outputDigest"))
                    }),
            )?;
            event(
                original,
                &prepared.view.project_id.to_string(),
                "supervisorNativeObserved",
                value,
            )?;
        }
    }
    runs.insert(run.id);
    Ok(())
}
fn worker_setup(
    key: &str,
    originals: &[&ExecutionContinuityOriginal],
    execution: &ExecutionSnapshot,
    runs: &mut BTreeSet<Uuid>,
) -> Result<()> {
    use crate::native_worker::{WorkerSetupRecord, WorkerSetupStage};
    require(originals.len() <= 2)?;
    let first: WorkerSetupRecord = canonical(originals[0].projection())?;
    let run = execution.runs.get(&first.run_id).ok_or_else(invalid)?;
    require(
        key == format!(
            "native.worker.setup.v1:{}:{}",
            first.run_id, first.action_id
        ) && first.revision == 1
            && first.stage == WorkerSetupStage::Intent
            && first.frame_digest.is_none()
            && first.native_session_id.is_none()
            && first.core_generation == run.lease.admitted_core_generation
            && !first.core_instance.is_nil()
            && !first.project_id.is_nil()
            && !first.dispatch_id.is_nil()
            && run.actions.contains_key(&first.action_id)
            && hex_digest(&first.request_digest)
            && hex_digest(&first.launch_digest),
    )?;
    for (index, original) in originals.iter().enumerate() {
        let current: WorkerSetupRecord = canonical(original.projection())?;
        let mut expected = first.clone();
        expected.revision = index as u64 + 1;
        if index == 1 {
            require(
                current.stage == WorkerSetupStage::Ready
                    && current.frame_digest.as_deref().is_some_and(hex_digest)
                    && current
                        .native_session_id
                        .as_deref()
                        .is_some_and(|s| !s.is_empty() && s.len() <= 256),
            )?;
            expected.stage = WorkerSetupStage::Ready;
            expected.frame_digest = current.frame_digest;
            expected.native_session_id = current.native_session_id;
        }
        require(
            serde_json::to_value(expected).map_err(persistence)? == *original.projection()
                && original.command_id()
                    == format!(
                        "native-worker-setup-{}.{}",
                        if index == 0 { "intent" } else { "ready" },
                        first.dispatch_id
                    ),
        )?;
        event(
            original,
            &first.project_id.to_string(),
            if index == 0 {
                "nativeWorkerSetupPrepared"
            } else {
                "nativeWorkerFramePrepared"
            },
            original.projection(),
        )?;
    }
    runs.insert(run.id);
    Ok(())
}
fn dispatch(
    key: &str,
    originals: &[&ExecutionContinuityOriginal],
    execution: &ExecutionSnapshot,
    admissions: &BTreeMap<Uuid, AdmissionOrigin>,
    runs: &mut BTreeSet<Uuid>,
) -> Result<()> {
    use crate::native_dispatch::NativeDispatchRecord;
    use codeswitch_runner::RunnerScope;
    let first: NativeDispatchRecord = canonical(originals[0].projection())?;
    let origin = admissions
        .get(&first.binding.dispatch_id)
        .ok_or_else(invalid)?;
    let admitted = &origin.attempt;
    let intent = codeswitch_providers::session::TurnBinding {
        core_instance: first.binding.core_instance.to_string(),
        core_generation: first.binding.core_generation,
        run_id: first.binding.run_id.to_string(),
        action_id: first.binding.action_id.to_string(),
        dispatch_id: first.binding.dispatch_id.to_string(),
        authority_digest: first.binding.authority_digest.clone(),
    };
    require(
        hash(&intent)? == admitted.intent_digest
            && !first.input_written
            && !first.provider_accepted
            && !first.input_echoed
            && first.native_turn_id.is_none()
            && first.provider_status.is_none()
            && !first.stop_requested
            && first.fault.is_none()
            && first.approval_request.is_none()
            && first.terminal.is_none(),
    )?;
    let AdmissionSubject::Worker {
        run_id,
        action_id,
        generation,
    } = admitted.subject
    else {
        return Err(invalid());
    };
    admission::subject(admitted, execution)?;
    require(
        key == format!("native.dispatch.v1.{run_id}.{action_id}")
            && first_sequence(originals[0])? > origin.event_sequence
            && first.project_id == admitted.project_id.to_string()
            && first.binding.run_id == run_id
            && first.binding.action_id == action_id
            && first.binding.core_instance == admitted.core_instance
            && first.binding.core_generation == admitted.core_generation
            && first.binding.runner_instance == admitted.runner_instance
            && first.binding.scope == (RunnerScope::ProjectWriter { generation })
            && first.wire_digest == admitted.request_hash
            && first.input_digest == admitted.input_hash
            && hex_digest(&first.launch_digest),
    )?;
    let mut previous_digest = String::new();
    for (index, original) in originals.iter().enumerate() {
        let record: NativeDispatchRecord = canonical(original.projection())?;
        require(
            record.revision == index as u64 + 1
                && record.binding == first.binding
                && record.project_id == first.project_id
                && record.wire_digest == first.wire_digest
                && record.input_digest == first.input_digest
                && record.launch_digest == first.launch_digest
                && record.effects == "unknown"
                && original.command_id()
                    == format!(
                        "native-observation.{}.{}",
                        record.binding.dispatch_id, record.revision
                    )
                && original.events().len() == 1,
        )?;
        let e = &original.events()[0];
        let kind = e
            .payload
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?;
        let payload = e.payload.get("payload").ok_or_else(invalid)?;
        if index == 0 {
            require(kind == "dispatchPrepared" && *payload == json!({}))?;
        }
        event(
            original,
            &record.project_id,
            "nativeDispatchObserved",
            &json!({"dispatchId":record.binding.dispatch_id,"runId":run_id,"actionId":action_id,"revision":record.revision,"kind":kind,"evidenceKind":"observed","simulation":false,"payload":payload}),
        )?;
        let mut unchained = record.clone();
        unchained.last_observation_digest = previous_digest;
        require(record.last_observation_digest == hash(&(kind, payload, unchained))?)?;
        previous_digest = record.last_observation_digest;
    }
    runs.insert(run_id);
    Ok(())
}
