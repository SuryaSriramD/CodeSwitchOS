//! Replays fixed lifecycle companion bookkeeping without creating a permit.
use super::*;
use crate::workspace_lifecycle::{
    LifecycleOrigin, LifecyclePhase, LifecycleRecord, LifecycleTarget, WorkspaceLifecycleSnapshot,
};
const KEY: &str = "workspace.lifecycle.v1";
const OP: &str = "workspace.lifecycle-operation.v1.";
const CANCEL: &str = "workspace.lifecycle.cancel.v1:";

fn registry(h: &History) -> Result<WorkspaceLifecycleSnapshot> {
    h.prior(KEY)
        .map_or(Ok(WorkspaceLifecycleSnapshot::default()), |p| {
            canonical(&p.value)
        })
}
fn save_registry(h: &mut History, mut state: WorkspaceLifecycleSnapshot) -> Result<()> {
    state.revision = state.revision.checked_add(1).ok_or_else(invalid)?;
    h.insert(KEY.into(), state.revision, encoded(&state)?)
}
fn scope(state: &WorkspaceLifecycleSnapshot, target: &LifecycleTarget) -> Option<PhysicalScope> {
    match target {
        LifecycleTarget::Workspace { workspace_id } => state
            .allocations
            .get(workspace_id)
            .map(|a| a.workspace_scope.clone()),
        LifecycleTarget::Volume { volume_id } => state
            .allocations
            .values()
            .find(|a| a.volume_id == *volume_id)
            .map(|a| a.volume_scope.clone()),
    }
}
pub(super) fn step(
    h: &mut History,
    o: &ExecutionContinuityOriginal,
    core: &ExecutionSnapshot,
) -> Result<bool> {
    if o.primary_key() == KEY {
        allocation(h, o)?;
    } else if o.primary_key().starts_with(OP) {
        operation(h, o, core)?;
    } else if o.primary_key().starts_with(CANCEL) {
        cancellation(h, o, core)?;
    } else {
        return Ok(false);
    }
    Ok(true)
}
fn allocation(h: &mut History, o: &ExecutionContinuityOriginal) -> Result<()> {
    let old = registry(h)?;
    let next: WorkspaceLifecycleSnapshot = canonical(o.projection())?;
    require(
        next.revision == o.result().revision
            && next.allocations.len() == old.allocations.len() + 1
            && next.allocations.len() <= 256
            && encoded(&next.active)? == encoded(&old.active)?,
    )?;
    for (id, a) in &old.allocations {
        require(next.allocations.get(id).map(encoded).transpose()?.as_ref() == Some(&encoded(a)?))?;
    }
    for (id, a) in &next.allocations {
        require(!id.is_nil() && a.binding.workspace_id == *id)?;
    }
    one_event(
        o,
        "application:workspace",
        "allocationRegistered",
        &json!({"revision":next.revision}),
    )?;
    h.primary(o, Some(WorkspaceReservationKind::Lifecycle))
}
fn operation(
    h: &mut History,
    o: &ExecutionContinuityOriginal,
    core: &ExecutionSnapshot,
) -> Result<()> {
    let id = key_id(o.primary_key(), OP)?;
    let v = o.projection();
    let record: LifecycleRecord = canonical(v)?;
    require(
        record.operation_id == id
            && record.revision == o.result().revision
            && valid_hash(&record.operation_digest)
            && valid_hash(string(v, "requestDigest")?),
    )?;
    same_core(v, "coreInstance", "coreGeneration", core)?;
    let origin = record.origin.as_ref().ok_or_else(invalid)?;
    let anchor_key = format!("workspace.lifecycle-origin.v1.{id}");
    let anchor = json!({"revision":1,"operation_id":id,"origin":origin});
    let prior = h.prior(o.primary_key()).map(|p| p.value.clone());
    let mut state = registry(h)?;
    if record.phase == LifecyclePhase::Intent {
        require(record.evidence_digest.is_none())?;
        let origin_value = field(v, "origin")?;
        if let Some(previous) = prior.as_ref() {
            require(
                field(previous, "origin")? == origin_value
                    && field(previous, "target")? == field(v, "target")?,
            )?;
            h.require_value(&anchor_key, &anchor)?;
        } else {
            require(id == derived_id(&format!("CodeSwitchOS/lifecycle/v1/{}", o.command_id())))?;
            match origin {
                LifecycleOrigin::Mutation(facts) => {
                    require(
                        facts.command_id == o.command_id()
                            && facts.operation_id == id
                            && facts.target == record.target
                            && facts.kind == record.kind
                            && facts.operation_digest == record.operation_digest
                            && Some(facts.core_instance) == core.core_instance
                            && facts.core_generation == core.core_generation,
                    )?;
                    for target in &facts.target_records {
                        let observed = h.prior(&target.key).ok_or_else(invalid)?;
                        require(
                            observed.revision == target.revision
                                && hash(&observed.value)? == target.digest,
                        )?;
                    }
                }
                LifecycleOrigin::ObservationOnly {
                    command_id,
                    operation_id,
                    target,
                } => require(
                    command_id == o.command_id()
                        && *operation_id == id
                        && *target == record.target
                        && record.observation_only,
                )?,
                LifecycleOrigin::LegacyQuarantined { .. } => return Err(invalid()),
            }
            h.insert(anchor_key.clone(), 1, anchor)?;
        }
        state.active.insert(
            id,
            crate::workspace_lifecycle::ActiveLifecycle {
                operation_id: id,
                target: record.target.clone(),
                scope: scope(&state, &record.target),
            },
        );
        save_registry(h, state)?;
        // These are the closed native service wrappers' fixed IDs. An unknown
        // external producer using this namespace is refused, not adopted.
        if let Some(suffix) = o.command_id().strip_prefix("lifecycle-service-") {
            require(valid_hash(suffix))?;
            let command_id = derived_id(&format!("CodeSwitchOS/lifecycle/v1/{}", o.command_id()));
            h.insert(format!("workspace.lifecycle-command.v1.{command_id}"),1,json!({"revision":1,"outerCommandId":o.command_id(),"operationId":id,"target":record.target,"kind":record.kind,"operationDigest":record.operation_digest}))?;
        }
        one_event(o, "application:workspace", "lifecycleIntent", v)?;
    } else {
        let old = prior.as_ref().ok_or_else(invalid)?;
        equal_except(old, v, &["revision", "phase", "evidenceDigest"])?;
        let previous: LifecycleRecord = canonical(old)?;
        require(state.active.contains_key(&id))?;
        let phase = match record.phase {
            LifecyclePhase::Started => {
                require(
                    previous.phase == LifecyclePhase::Intent && record.evidence_digest.is_none(),
                )?;
                "Started"
            }
            LifecyclePhase::Uncertain => {
                require(previous.phase == LifecyclePhase::Started)?;
                "Uncertain"
            }
            LifecyclePhase::Settled => {
                require(
                    previous.phase == LifecyclePhase::Started
                        && !record.requires_quiescence
                        && record.kind != crate::workspace_lifecycle::LifecycleKind::RuntimeProbe,
                )?;
                state.active.remove(&id);
                save_registry(h, state)?;
                "Settled"
            }
            LifecyclePhase::Intent => return Err(invalid()),
        };
        require(o.command_id() == format!("lifecycle-{id}-{}-{phase}", string(v, "claimId")?))?;
        h.require_value(&anchor_key, &anchor)?;
        one_event(o, "application:workspace", "lifecycleObserved", v)?;
    }
    h.primary(o, Some(WorkspaceReservationKind::Lifecycle))
}
fn cancellation(
    h: &mut History,
    o: &ExecutionContinuityOriginal,
    core: &ExecutionSnapshot,
) -> Result<()> {
    require(
        o.primary_key() == format!("{CANCEL}{}", text_hash(o.command_id()))
            && o.result().revision == 1,
    )?;
    let v = o.projection();
    only_fields(v, &["request_digest", "record"])?;
    require(valid_hash(string(v, "request_digest")?))?;
    let record = field(v, "record")?;
    let typed: crate::workspace_lifecycle::LifecycleCancellationRecord = canonical(record)?;
    require(
        typed.version == 1
            && !typed.execution_available
            && typed.execution_revision == core.revision,
    )?;
    same_core(record, "coreInstance", "coreGeneration", core)?;
    let key = format!("{OP}{}", typed.operation_id);
    let old = h.prior(&key).ok_or_else(invalid)?.clone();
    let original: LifecycleRecord = canonical(&old.value)?;
    require(
        old.revision == 1
            && typed.original_revision == 1
            && typed.settled_revision == 2
            && original.phase == LifecyclePhase::Intent
            && !original.observation_only
            && !original.requires_quiescence,
    )?;
    let Some(LifecycleOrigin::Mutation(origin)) = original.origin.as_ref() else {
        return Err(invalid());
    };
    require(
        hash(origin.as_ref())? == typed.origin_digest
            && origin.command_id == typed.original_intent_command_id,
    )?;
    let mut next = old.value.clone();
    next["revision"] = json!(2);
    next["phase"] = json!("settled");
    next["evidenceDigest"] = json!(hash(&typed)?);
    let mut state = registry(h)?;
    require(
        state.active.remove(&typed.operation_id).is_some()
            && typed.lifecycle_revision == state.revision.checked_add(1).ok_or_else(invalid)?,
    )?;
    save_registry(h, state)?;
    h.insert(key, 2, next)?;
    one_event(o, "application:workspace", "lifecycleUnstartedCancelled", v)?;
    h.primary(o, Some(WorkspaceReservationKind::Lifecycle))
}
