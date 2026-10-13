//! Recovery that proves an effect was never started. It is not native quiescence.
//! Started mutations, observation retries, legacy origins and writers stay fenced.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LifecycleRecoveryState {
    OriginalUnstartedIntent,
    OwnerActive,
    AlreadySettled,
    RequiresQuiescence,
    ObservationRecoveryRequired,
    LegacyQuarantined,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleRecoveryAssessment {
    pub operation_id: Uuid,
    pub operation_revision: u64,
    pub lifecycle_revision: u64,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub state: LifecycleRecoveryState,
    pub execution_available: bool,
}
/// Core-only request. No renderer actor, process identity or claimed quiescence.
#[derive(Debug, Clone, Serialize)]
pub struct CancelUnstartedLifecycleCommand {
    pub command_id: String,
    pub operation_id: Uuid,
    pub expected_operation_revision: u64,
    pub expected_lifecycle_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleCancellationRecord {
    pub version: u32,
    pub operation_id: Uuid,
    pub original_revision: u64,
    pub settled_revision: u64,
    pub origin_digest: String,
    pub original_intent_command_id: String,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub lifecycle_revision: u64,
    pub execution_revision: u64,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleCancellationReceipt {
    pub record: LifecycleCancellationRecord,
    pub duplicate: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedCancellation {
    request_digest: String,
    record: LifecycleCancellationRecord,
}
impl WorkspaceLifecycleService<'_> {
    /// Authenticate a normal effect callback's settlement without exposing its claim ID.
    /// Original-intent cancellation has its own receipt and never satisfies this check.
    pub(crate) fn validate_native_settlement(&self, record: &LifecycleRecord) -> Result<()> {
        let proof = self
            .store
            .load_command_evidence(
                &operation_key(record.operation_id),
                &format!(
                    "lifecycle-{}-{}-Settled",
                    record.operation_id, record.claim_id
                ),
            )
            .map_err(persistence)?
            .ok_or_else(integrity)?;
        if record.phase != LifecyclePhase::Settled
            || record.requires_quiescence
            || proof.result.revision != record.revision
            || proof.projection != value(record)?
            || proof.events.len() != 1
            || proof.events[0].kind != "lifecycleObserved"
            || proof.events[0].payload != proof.projection
        {
            return Err(integrity());
        }
        Ok(())
    }

    /// A bounded advisory view. Only cancel_unstarted performs guarded mutation.
    pub fn inspect_recovery(
        &self,
        session: &CoreSession,
        operation_id: Uuid,
    ) -> Result<LifecycleRecoveryAssessment> {
        current_execution(self.store, session)?;
        let registry = self.snapshot()?;
        let record = self.operation(operation_id)?.ok_or_else(integrity)?;
        let state = if record.phase == LifecyclePhase::Settled {
            LifecycleRecoveryState::AlreadySettled
        } else if record
            .origin
            .as_ref()
            .is_none_or(LifecycleOrigin::is_quarantined)
        {
            LifecycleRecoveryState::LegacyQuarantined
        } else if record.requires_quiescence
            || (!record.observation_only && record.phase != LifecyclePhase::Intent)
        {
            LifecycleRecoveryState::RequiresQuiescence
        } else if record.observation_only || record.revision != 1 {
            LifecycleRecoveryState::ObservationRecoveryRequired
        } else {
            original_unstarted(self.store, &record)?;
            match self
                .store
                .workspace_lifecycle_guard(&operation_id.to_string())
            {
                Ok(guard) => {
                    guard.validate().map_err(persistence)?;
                    LifecycleRecoveryState::OriginalUnstartedIntent
                }
                Err(codeswitch_storage::Error::DispatchBusy) => LifecycleRecoveryState::OwnerActive,
                Err(error) => return Err(persistence(error)),
            }
        };
        current_execution(self.store, session)?;
        Ok(LifecycleRecoveryAssessment {
            operation_id,
            operation_revision: record.revision,
            lifecycle_revision: registry.revision,
            core_instance: session.instance(),
            core_generation: session.generation(),
            state,
            execution_available: false,
        })
    }

    /// Cancel only the original authenticated Intent before any Started transition.
    /// Acquiring an owner lock alone is never enough: the original receipt proves no
    /// authorized native callback began. No action result or writer release is created.
    pub fn cancel_unstarted(
        &self,
        session: &CoreSession,
        command: &CancelUnstartedLifecycleCommand,
    ) -> Result<LifecycleCancellationReceipt> {
        self.cancel_unstarted_with_guards(session, command, &[])
    }

    /// Trusted broker guards join the cancellation transaction. Historical duplicate
    /// reads must still satisfy these guards; no old receipt bypasses current scope.
    pub(crate) fn cancel_unstarted_with_guards(
        &self,
        session: &CoreSession,
        command: &CancelUnstartedLifecycleCommand,
        broker_guards: &[ProjectionGuard],
    ) -> Result<LifecycleCancellationReceipt> {
        validate_command(&command.command_id)?;
        validate_broker_guards(self.store, broker_guards)?;
        if command.operation_id.is_nil() || command.expected_operation_revision == 0 {
            return Err(integrity());
        }
        current_execution(self.store, session)?;
        if let Some(receipt) = cancellation_receipt(self.store, command)? {
            current_execution(self.store, session)?;
            validate_broker_guards(self.store, broker_guards)?;
            return Ok(receipt);
        }
        let owner = self
            .store
            .workspace_lifecycle_guard(&command.operation_id.to_string())
            .map_err(persistence)?;
        owner.validate().map_err(persistence)?;
        let mut registry = self.snapshot()?;
        let execution = current_execution(self.store, session)?;
        let mut operation = self
            .operation(command.operation_id)?
            .ok_or_else(integrity)?;
        check_revision(command.expected_operation_revision, operation.revision)?;
        check_revision(command.expected_lifecycle_revision, registry.revision)?;
        let origin = original_unstarted(self.store, &operation)?;
        let active = registry
            .active
            .get(&operation.operation_id)
            .ok_or_else(integrity)?;
        if active.target != operation.target || active.scope != origin.scope {
            return Err(integrity());
        }
        if let Some(scope) = &active.scope {
            scope.verify()?;
        }
        ensure_no_writer(&execution, active.scope.as_ref())?;
        let mut guards = original_target_guards(self.store, origin)?;
        guards.extend_from_slice(broker_guards);
        guards.push(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: execution.revision,
        });
        let record = LifecycleCancellationRecord {
            version: 1,
            operation_id: operation.operation_id,
            original_revision: operation.revision,
            settled_revision: next_revision(operation.revision)?,
            origin_digest: digest(origin)?,
            original_intent_command_id: origin.command_id.clone(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            lifecycle_revision: next_revision(registry.revision)?,
            execution_revision: execution.revision,
            execution_available: false,
        };
        operation.revision = record.settled_revision;
        operation.phase = LifecyclePhase::Settled;
        operation.evidence_digest = Some(digest(&record)?);
        // Keep the original operation/claim/core provenance. This receipt separately
        // records the core that cancelled it; it is not a new lifecycle permit.
        registry.active.remove(&operation.operation_id);
        registry.revision = record.lifecycle_revision;
        let stored = SavedCancellation {
            request_digest: digest(command)?,
            record: record.clone(),
        };
        let key = cancellation_key(&command.command_id);
        let updates = [
            ProjectionUpdate {
                key: operation_key(operation.operation_id),
                expected_revision: command.expected_operation_revision,
                value: value(&operation)?,
            },
            ProjectionUpdate {
                key: KEY.into(),
                expected_revision: command.expected_lifecycle_revision,
                value: value(&registry)?,
            },
        ];
        let mut inventory = operation_inventory(
            &operation,
            original_attribution(self.store, &operation)?,
            &registry,
            &updates,
        )?;
        // The cancellation body contains the operation identity, while its
        // operation companion retains the full original target lineage.
        let resources = vec![native_reference(operation_key(operation.operation_id))];
        inventory.primary.resources = resources.clone();
        inventory.command.resources = resources.clone();
        inventory.events[0].resources = resources;
        let result = self.store.commit_with_inventory(
            &key,
            0,
            &command.command_id,
            &value(&stored)?,
            &[event("lifecycleUnstartedCancelled", &stored)?],
            &updates,
            &guards,
            &inventory,
        );
        if let Err(error) = result {
            if let Some(receipt) = cancellation_receipt(self.store, command)? {
                current_execution(self.store, session)?;
                validate_broker_guards(self.store, broker_guards)?;
                return Ok(receipt);
            }
            return Err(persistence(error));
        }
        current_execution(self.store, session)?;
        Ok(LifecycleCancellationReceipt {
            record,
            duplicate: false,
        })
    }

    /// Read an exact immutable cancellation without replaying its mutation. The
    /// broker authenticates current selected scope before and after this lookup.
    pub(crate) fn cancellation_history(
        &self,
        session: &CoreSession,
        command_id: &str,
    ) -> Result<Option<LifecycleCancellationReceipt>> {
        validate_command(command_id)?;
        current_execution(self.store, session)?;
        let Some(proof) = self
            .store
            .load_command_evidence(&cancellation_key(command_id), command_id)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let saved: SavedCancellation =
            serde_json::from_value(proof.projection).map_err(persistence)?;
        let command = CancelUnstartedLifecycleCommand {
            command_id: command_id.into(),
            operation_id: saved.record.operation_id,
            expected_operation_revision: saved.record.original_revision,
            expected_lifecycle_revision: saved
                .record
                .lifecycle_revision
                .checked_sub(1)
                .ok_or_else(integrity)?,
        };
        let receipt = cancellation_receipt(self.store, &command)?;
        current_execution(self.store, session)?;
        Ok(receipt)
    }
}
fn validate_broker_guards(store: &Store, guards: &[ProjectionGuard]) -> Result<()> {
    for guard in guards {
        let actual = store
            .load_projection(&guard.key)
            .map_err(persistence)?
            .map_or(0, |record| record.revision);
        check_revision(guard.expected_revision, actual)?;
    }
    Ok(())
}
fn cancellation_key(command: &str) -> String {
    format!(
        "workspace.lifecycle.cancel.v1:{:x}",
        Sha256::digest(command.as_bytes())
    )
}
fn cancellation_receipt(
    store: &Store,
    command: &CancelUnstartedLifecycleCommand,
) -> Result<Option<LifecycleCancellationReceipt>> {
    let Some(proof) = store
        .load_command_evidence(&cancellation_key(&command.command_id), &command.command_id)
        .map_err(persistence)?
    else {
        return Ok(None);
    };
    let stored: SavedCancellation =
        serde_json::from_value(proof.projection.clone()).map_err(persistence)?;
    if stored.request_digest != digest(command)?
        || stored.record.version != 1
        || stored.record.operation_id != command.operation_id
        || stored.record.original_revision != command.expected_operation_revision
        || stored.record.settled_revision
            != command
                .expected_operation_revision
                .checked_add(1)
                .ok_or_else(integrity)?
        || stored.record.lifecycle_revision
            != command
                .expected_lifecycle_revision
                .checked_add(1)
                .ok_or_else(integrity)?
        || stored.record.execution_available
        || proof.result.revision != 1
        || proof.events.len() != 1
        || proof.events[0].kind != "lifecycleUnstartedCancelled"
        || proof.events[0].payload != proof.projection
    {
        return Err(integrity());
    }
    Ok(Some(LifecycleCancellationReceipt {
        record: stored.record,
        duplicate: true,
    }))
}
fn original_unstarted<'a>(
    store: &Store,
    record: &'a LifecycleRecord,
) -> Result<&'a MutationOrigin> {
    let Some(LifecycleOrigin::Mutation(origin)) = &record.origin else {
        return Err(denied(
            "Only an original never-started mutation intent can be cancelled",
        ));
    };
    if record.phase != LifecyclePhase::Intent
        || record.revision != 1
        || record.observation_only
        || record.requires_quiescence
        || record.evidence_digest.is_some()
    {
        return Err(denied(
            "Started or recovered lifecycle work requires independent reconciliation",
        ));
    }
    let proof = store
        .load_command_evidence(&operation_key(record.operation_id), &origin.command_id)
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    if proof.result.revision != 1
        || proof.projection != value(record)?
        || proof.events.len() != 1
        || proof.events[0].kind != "lifecycleIntent"
        || proof.events[0].payload != proof.projection
    {
        return Err(integrity());
    }
    Ok(origin)
}
fn original_target_guards(store: &Store, origin: &MutationOrigin) -> Result<Vec<ProjectionGuard>> {
    let mut keys = Vec::new();
    if let Some(id) = origin.volume_id {
        keys.push(format!("workspace.storage.volume.v1:{id}"));
        keys.push(format!("workspace.managed.mount.v1:{id}"));
    }
    if let LifecycleTarget::Workspace { workspace_id } = origin.target {
        keys.push(format!("workspace.managed.repository.v1:{workspace_id}"));
    }
    keys.into_iter()
        .map(|key| {
            let current = store.load_projection(&key).map_err(persistence)?;
            let original = origin.target_records.iter().find(|r| r.key == key);
            match (&current, original) {
                (None, None) => {}
                (Some(current), Some(original))
                    if current.revision == original.revision
                        && digest(&current.value)? == original.digest => {}
                _ => {
                    return Err(denied(
                        "Lifecycle target metadata changed before cancellation",
                    ))
                }
            }
            Ok(ProjectionGuard {
                key,
                expected_revision: current.map_or(0, |r| r.revision),
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "workspace_lifecycle_recovery_tests.rs"]
mod tests;
