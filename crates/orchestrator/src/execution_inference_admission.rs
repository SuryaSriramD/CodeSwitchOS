//! Admission history never recreates a permit. Submission remains unresolved
//! until the exact independently reconciled original execution owner closes.
use super::*;

pub(super) fn subject(attempt: &AdmittedAttempt, execution: &ExecutionSnapshot) -> Result<()> {
    require(
        !attempt.dispatch_id.is_nil()
            && !attempt.project_id.is_nil()
            && !attempt.conversation_id.is_nil()
            && !attempt.profile_id.is_nil()
            && !attempt.runner_instance.is_nil()
            && attempt.core_generation > 0
            && !attempt.core_instance.is_nil()
            && hex_digest(&attempt.request_digest)
            && hex_digest(&attempt.request_hash)
            && hex_digest(&attempt.input_hash)
            && hex_digest(&attempt.intent_digest),
    )?;
    let action = match &attempt.subject {
        AdmissionSubject::Worker {
            run_id,
            generation,
            action_id,
        } => {
            let run = execution.runs.get(run_id).ok_or_else(invalid)?;
            require(
                run.lease.generation == *generation
                    && run.lease.admitted_core_generation == attempt.core_generation
                    && run.bindings.runner_instance == attempt.runner_instance
                    && run.bindings.connection == attempt.connection,
            )?;
            run.actions.get(action_id).ok_or_else(invalid)?
        }
        AdmissionSubject::Supervisor {
            run_id,
            generation,
            action_id,
        } => {
            let run = execution.supervisor_runs.get(run_id).ok_or_else(invalid)?;
            require(
                run.generation == *generation
                    && run.admitted_core_generation == attempt.core_generation
                    && run.bindings.runner_instance == attempt.runner_instance
                    && run.bindings.connection == attempt.connection
                    && run.bindings.project_id == attempt.project_id
                    && run.bindings.conversation_id == attempt.conversation_id,
            )?;
            run.actions.get(action_id).ok_or_else(invalid)?
        }
        AdmissionSubject::Conversation { .. } => return Ok(()), // separately captured native chat domain
    };
    require(
        action.kind == ActionKind::ModelAttempt && action.dispatch_id == Some(attempt.dispatch_id),
    )
}
fn closed(attempt: &AdmittedAttempt, execution: &ExecutionSnapshot) -> bool {
    match attempt.subject {
        AdmissionSubject::Worker {
            run_id, generation, ..
        } => execution.runs.get(&run_id).is_some_and(|r| {
            r.lease.generation == generation
                && r.lease.state == LeaseState::Released
                && r.release_evidence.is_some()
                && r.actions.values().all(|a| a.state.terminal())
        }),
        AdmissionSubject::Supervisor {
            run_id, generation, ..
        } => execution.supervisor_runs.get(&run_id).is_some_and(|r| {
            r.generation == generation
                && r.state == SupervisorRunState::Closed
                && r.close_evidence.is_some()
                && r.actions.values().all(|a| a.state.terminal())
        }),
        AdmissionSubject::Conversation {
            run_id, generation, ..
        } => execution.direct_chat_runs.get(&run_id).is_some_and(|r| {
            r.finished
                && r.leases
                    .iter()
                    .all(|l| l.generation == generation && l.state == LeaseState::Released)
        }),
    }
}
pub(super) fn step(
    before: &AdmissionSnapshot,
    after: &AdmissionSnapshot,
    execution_before: &ExecutionSnapshot,
    execution_after: &ExecutionSnapshot,
    original: &ExecutionContinuityOriginal,
    admitted: &mut BTreeMap<Uuid, AdmissionOrigin>,
) -> Result<()> {
    require(
        after.revision == original.result().revision
            && after.revision == before.revision + 1
            && before
                .attempts
                .keys()
                .all(|id| after.attempts.contains_key(id)),
    )?;
    // This census cannot settle the distinct reviewer owner. A retained active
    // count (or malformed aggregate) must never become global inference idle.
    for (key, count) in &after.reviewer_capacity {
        count.validate(key)?;
        require(count.active == 0)?;
    }
    let changed = after
        .attempts
        .iter()
        .filter(|(id, value)| {
            before.attempts.get(*id).is_none_or(|old| {
                serde_json::to_value(old).ok() != serde_json::to_value(value).ok()
            })
        })
        .collect::<Vec<_>>();
    require(changed.len() <= 1)?;
    let Some((id, attempt)) = changed.first().copied() else {
        // Settings/enrollment history contributes no submission authority. It
        // still cannot remove/change an attempt, and its exact P remains sealed.
        require(!original.events().iter().any(|e| {
            matches!(
                e.kind.as_str(),
                "inferenceAdmitted"
                    | "transportSubmissionClaimed"
                    | "admissionReservationReconciled"
                    | "conversationInferenceAdmitted"
                    | "conversationSubmissionClaimed"
            )
        }))?;
        return Ok(());
    };
    require(*id == attempt.dispatch_id)?;
    subject(attempt, execution_after)?;
    if let Some(old) = before.attempts.get(id) {
        let mut expected = old.clone();
        expected.state = attempt.state;
        require(
            serde_json::to_value(expected).map_err(persistence)?
                == serde_json::to_value(attempt).map_err(persistence)?,
        )?;
        match attempt.state {
            AdmissionState::Claimed => {
                require(
                    old.state == AdmissionState::Reserved
                        && execution_before.core_instance == Some(attempt.core_instance)
                        && execution_before.core_generation == attempt.core_generation,
                )?;
                if matches!(attempt.subject, AdmissionSubject::Conversation { .. }) {
                    require(original.command_id() == format!("conversation-claim:{id}"))?;
                    event(
                        original,
                        &attempt.project_id.to_string(),
                        "conversationSubmissionClaimed",
                        &json!({"dispatchId":id}),
                    )?;
                } else {
                    require(original.command_id() == format!("admission-claim-{id}"))?;
                    event(
                        original,
                        &attempt.project_id.to_string(),
                        "transportSubmissionClaimed",
                        &json!({"dispatchId":id,"coreGeneration":attempt.core_generation}),
                    )?;
                }
            }
            AdmissionState::Reconciled => {
                require(
                    old.state != AdmissionState::Reconciled && closed(attempt, execution_before),
                )?;
                event(
                    original,
                    "application:admission",
                    "admissionReservationReconciled",
                    &json!({"coreGeneration":execution_before.core_generation,"revision":after.revision}),
                )?;
            }
            AdmissionState::Reserved => return Err(invalid()),
        }
    } else {
        require(
            attempt.state == AdmissionState::Reserved
                && after.last_command_digest == attempt.request_digest
                && execution_after.core_instance == Some(attempt.core_instance)
                && execution_after.core_generation == attempt.core_generation,
        )?;
        if matches!(attempt.subject, AdmissionSubject::Conversation { .. }) {
            require(
                original.events().len() == 1
                    && original.events()[0].kind == "conversationInferenceAdmitted"
                    && original.events()[0].project_id == attempt.project_id.to_string()
                    && original.events()[0].payload.get("dispatchId") == Some(&json!(id)),
            )?;
        } else {
            require(
                original.events().len() == 2
                    && original.events()[0].kind == "executionAuthorityChanged"
                    && original.events()[0].project_id == EVENTS,
            )?;
            let e = &original.events()[1];
            require(
                e.kind == "inferenceAdmitted"
                    && e.project_id == attempt.project_id.to_string()
                    && e.payload
                        == json!({"dispatchId":id,"subject":attempt.subject,"contextHash":attempt.context_hash}),
            )?;
        }
        require(
            admitted
                .insert(
                    *id,
                    AdmissionOrigin {
                        attempt: attempt.clone(),
                        event_sequence: original.events().last().ok_or_else(invalid)?.sequence,
                    },
                )
                .is_none(),
        )?;
    }
    Ok(())
}
