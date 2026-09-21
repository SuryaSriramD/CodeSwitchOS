//! Fresh observation attribution from the original admitted turn, never selection.
use super::*;
use crate::admission::{AdmissionSnapshot, AdmissionState, AdmittedAttempt};
use codeswitch_storage::{CommandEvidence, CommitInventory};

/// Private live provenance. It grants no operation and has no history constructor.
/// Keep the original receipt rather than looking up whichever project is selected.
pub(super) struct Origin {
    command_id: String,
    revision: u64,
    admitted: AdmittedAttempt,
    launch_digest: String,
}
impl Origin {
    pub(super) fn admitted(
        request: &AdmitRequest,
        admitted: &AdmittedAttempt,
        initial: &NativeDispatchRecord,
    ) -> Result<Self> {
        if request.dispatch_id != admitted.dispatch_id
            || serde_json::to_value(&request.subject).map_err(persistence)?
                != serde_json::to_value(&admitted.subject).map_err(persistence)?
            || request.profile_id != admitted.profile_id
            || admitted.state != AdmissionState::Reserved
            || initial.revision != 0
            || !initial.last_observation_digest.is_empty()
        {
            return Err(invalid());
        }
        let origin = Self {
            command_id: request.command_id.clone(),
            revision: request
                .expected_revision
                .checked_add(1)
                .ok_or_else(invalid)?,
            admitted: admitted.clone(),
            launch_digest: initial.launch_digest.clone(),
        };
        origin.record(initial)?;
        Ok(origin)
    }

    pub(super) fn input_source(&self, store: &Store) -> Result<super::input::OriginalAdmission> {
        self.authenticate(store)?;
        Ok(super::input::OriginalAdmission {
            command_id: self.command_id.clone(),
            revision: self.revision,
            attempt: self.admitted.clone(),
        })
    }

    fn record(&self, record: &NativeDispatchRecord) -> Result<()> {
        let a = &self.admitted;
        let AdmissionSubject::Worker {
            run_id,
            action_id,
            generation,
        } = &a.subject
        else {
            return Err(invalid());
        };
        let b = &record.binding;
        let intent = TurnBinding {
            core_instance: b.core_instance.to_string(),
            core_generation: b.core_generation,
            run_id: b.run_id.to_string(),
            action_id: b.action_id.to_string(),
            dispatch_id: b.dispatch_id.to_string(),
            authority_digest: b.authority_digest.clone(),
        };
        if record.project_id != a.project_id.to_string()
            || a.project_id.is_nil()
            || b.run_id != *run_id
            || b.action_id != *action_id
            || b.scope
                != (RunnerScope::ProjectWriter {
                    generation: *generation,
                })
            || b.core_instance != a.core_instance
            || b.core_generation != a.core_generation
            || b.runner_instance != a.runner_instance
            || b.dispatch_id != a.dispatch_id
            || record.wire_digest != a.request_hash
            || record.input_digest != a.input_hash
            || record.launch_digest != self.launch_digest
            || digest(&serde_json::to_vec(&intent).map_err(persistence)?) != a.intent_digest
            || record.effects != "unknown"
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn authenticate(&self, store: &Store) -> Result<()> {
        let proof = store
            .load_command_evidence(crate::admission::KEY, &self.command_id)
            .map_err(persistence)?
            .ok_or_else(invalid)?;
        self.admission_proof(&proof)
    }

    fn admission_proof(&self, proof: &CommandEvidence) -> Result<()> {
        let saved: AdmissionSnapshot =
            serde_json::from_value(proof.projection.clone()).map_err(|_| invalid())?;
        let a = &self.admitted;
        let AdmissionSubject::Worker {
            run_id,
            action_id,
            generation,
        } = a.subject
        else {
            return Err(invalid());
        };
        let attempt = saved.attempts.get(&a.dispatch_id).ok_or_else(invalid)?;
        if proof.result.revision != self.revision
            || saved.revision != self.revision
            || saved.last_command_digest != a.request_digest
            || serde_json::to_value(attempt).map_err(persistence)?
                != serde_json::to_value(a).map_err(persistence)?
            || proof.events.len() != 2
        {
            return Err(invalid());
        }
        let execution = &proof.events[0];
        let admission = &proof.events[1];
        if execution.project_id != "application:execution"
            || execution.kind != "executionAuthorityChanged"
            || execution.payload
                != json!({"coreGeneration":a.core_generation,
                "operation":ExecutionOperation::MarkDispatched {
                    run_id, action_id, writer_generation:generation, dispatch_id:a.dispatch_id }})
            || admission.project_id != a.project_id.to_string()
            || admission.kind != "inferenceAdmitted"
            || admission.payload
                != json!({"dispatchId":a.dispatch_id,
                "subject":a.subject,"contextHash":a.context_hash})
        {
            return Err(invalid());
        }
        Ok(())
    }
}

/// Called only after the exact historical ACK branch, with the original gate held.
pub(super) fn for_commit(
    store: &Store,
    origin: &Origin,
    staged: &NativeDispatchRecord,
    previous_digest: &str,
) -> Result<CommitInventory> {
    origin.authenticate(store)?;
    origin.record(staged)?;
    let prior = staged.revision.checked_sub(1).ok_or_else(invalid)?;
    let key = key(staged.binding.run_id, staged.binding.action_id);
    let latest = store.latest_command_id(&key).map_err(persistence)?;
    let head = store.load_projection(&key).map_err(persistence)?;
    if prior == 0 {
        if latest.is_some() || head.is_some() || !previous_digest.is_empty() {
            return Err(invalid());
        }
    } else {
        let command = command(staged.binding.dispatch_id, prior);
        if latest.as_deref() != Some(command.as_str()) {
            return Err(invalid());
        }
        let proof = store
            .load_command_evidence(&key, &command)
            .map_err(persistence)?
            .ok_or_else(invalid)?;
        let record = native_record(origin, &proof, prior)?;
        let head = head.ok_or_else(invalid)?;
        if head.revision != prior
            || head.value != proof.projection
            || record.last_observation_digest != previous_digest
        {
            return Err(invalid());
        }
        // Authenticate this receipt's chained digest with at most one preceding
        // immutable lookup. No mutable history or unbounded chain walk is used.
        let before = if prior == 1 {
            String::new()
        } else {
            let proof = store
                .load_command_evidence(&key, &command_id(staged, prior - 1))
                .map_err(persistence)?
                .ok_or_else(invalid)?;
            native_record(origin, &proof, prior - 1)?.last_observation_digest
        };
        let mut original = record.clone();
        original.last_observation_digest = before;
        let event = &proof.events[0];
        if digest(
            &serde_json::to_vec(&(&event.payload["kind"], &event.payload["payload"], &original))
                .map_err(persistence)?,
        ) != record.last_observation_digest
        {
            return Err(invalid());
        }
    }
    Ok(CommitInventory::project(
        &origin.admitted.project_id.to_string(),
        1,
    ))
}
fn native_record(
    origin: &Origin,
    proof: &CommandEvidence,
    revision: u64,
) -> Result<NativeDispatchRecord> {
    let record: NativeDispatchRecord =
        serde_json::from_value(proof.projection.clone()).map_err(|_| invalid())?;
    origin.record(&record)?;
    if record.revision != revision || proof.result.revision != revision || proof.events.len() != 1 {
        return Err(invalid());
    }
    let event = &proof.events[0];
    let kind = event.payload["kind"].as_str().ok_or_else(invalid)?;
    let payload = event.payload.get("payload").ok_or_else(invalid)?;
    if event.project_id != record.project_id
        || event.kind != "nativeDispatchObserved"
        || event.payload
            != json!({"dispatchId":record.binding.dispatch_id,
            "runId":record.binding.run_id,"actionId":record.binding.action_id,
            "revision":revision,"kind":kind,"evidenceKind":"observed",
            "simulation":false,"payload":payload})
    {
        return Err(invalid());
    }
    Ok(record)
}
fn command(dispatch: Uuid, revision: u64) -> String {
    format!("native-observation.{dispatch}.{revision}")
}
fn command_id(record: &NativeDispatchRecord, revision: u64) -> String {
    command(record.binding.dispatch_id, revision)
}
fn invalid() -> Error {
    denied("Native observation original ownership evidence is inconsistent")
}
