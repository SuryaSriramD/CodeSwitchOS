//! Explicit consuming detach for an already safe live scope. This never clears
//! an earlier uncertain mutation, releases a writer, or activates an edited tree.
use super::*;
use crate::{
    execution::{self, CoreSession, ExecutionAuthority, PhysicalScope},
    workspace_lifecycle::{
        self, LifecycleKind, LifecyclePhase, LifecycleTarget, WorkspaceLifecycleService,
    },
};
use codeswitch_storage::ProjectionUpdate;
use codeswitch_workspace::{VolumeLifecycleState, VolumeStatus};

mod sealed {
    pub trait Sealed {}
}
/// Implemented only for the native owned volume and module-private fixtures.
/// Renderer data and external trait implementations cannot fabricate completion.
pub trait DetachableWorkspaceMount: HeldWorkspaceMount + sealed::Sealed {
    fn detach_verified(self, options: &VolumeOperationOptions) -> Result<DetachedMountEvidence>;
}
/// A completion observed by the consuming native primitive, not generic quiescence.
pub struct DetachedMountEvidence {
    status: VolumeStatus,
    // Retain the image/container lease across durable observation and the outer
    // settlement attempt. If that attempt fails, dropping releases only this OS
    // ownership lock: the unresolved durable lifecycle fence remains in force.
    _native_lease: Option<WorkspaceVolume>,
}
impl sealed::Sealed for MountedVolume {}
impl DetachableWorkspaceMount for MountedVolume {
    fn detach_verified(self, options: &VolumeOperationOptions) -> Result<DetachedMountEvidence> {
        let volume = self.detach_with_options(options).map_err(workspace_error)?;
        let status = volume.durable_status();
        validate_detached(&status)?;
        Ok(DetachedMountEvidence {
            status,
            _native_lease: Some(volume),
        })
    }
}
/// Trusted core command. A broker must resolve the live owner; metadata cannot recreate it.
#[derive(Debug, Clone, Serialize)]
pub struct DetachWorkspaceCommand {
    pub command_id: String,
    pub volume_id: Uuid,
    pub expected_mount_revision: u64,
    pub expected_lifecycle_revision: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManagedDetachPhase {
    Intent,
    ObservedDetached,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManagedDetachRecord {
    pub revision: u64,
    pub command_id: String,
    pub volume_id: Uuid,
    pub phase: ManagedDetachPhase,
    pub lifecycle_operation_id: Uuid,
    pub original_mount: MountSnapshot,
    pub original_scope: PhysicalScope,
    pub observed_mount: Option<MountSnapshot>,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub execution_available: bool,
    request_digest: String,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedDetachReceipt {
    pub record: ManagedDetachRecord,
    /// False for a committed native result whose outer lifecycle settlement was lost.
    pub lifecycle_settled: bool,
    pub duplicate: bool,
}
impl<'a, M: DetachableWorkspaceMount> ManagedVolume<'a, M> {
    /// Drop every repository/execution borrow before calling. All unreleased writers
    /// (including Prepared and Unknown) and overlapping lifecycle work exclude detach.
    /// Native work runs outside SQL/UI locks; the exact operation lock stays held.
    pub fn detach(
        self,
        session: &CoreSession,
        command: &DetachWorkspaceCommand,
        options: &VolumeOperationOptions,
    ) -> Result<ManagedDetachReceipt> {
        validate_detach_command(command)?;
        current_core(self.store, session)?;
        if command.volume_id != self.snapshot.volume_id
            || command.expected_mount_revision != self.snapshot.revision
        {
            return Err(Error::Permission(
                "Detach command differs from the held mount".into(),
            ));
        }
        if detach_record(self.store, command)?.is_some() {
            return Err(Error::Permission(
                "This detach already has an intent or outcome; native effects cannot replay".into(),
            ));
        }
        self.verify(options)?;
        let registry = WorkspaceLifecycleService::new(self.store).snapshot()?;
        check_revision(command.expected_lifecycle_revision, registry.revision)?;
        let original_scope = PhysicalScope::observe(&self.root.path)?;
        for allocation in registry
            .allocations
            .values()
            .filter(|a| a.volume_id == command.volume_id)
        {
            if allocation.volume_uuid != self.mount.volume_uuid()
                || allocation.volume_scope != original_scope
            {
                return Err(Error::Permission(
                    "Detach allocation differs from the held physical volume".into(),
                ));
            }
        }
        let permit = workspace_lifecycle::service_permit_for_command_with_target(
            self.store,
            session,
            LifecycleTarget::Volume {
                volume_id: command.volume_id,
            },
            LifecycleKind::Detach,
            &command.command_id,
            &(&self.snapshot.app_owned_root, command),
            false,
            &workspace_lifecycle::ServiceTargetContext {
                volume_id: command.volume_id,
                volume_uuid: self.snapshot.volume_uuid.clone(),
                app_root: self.snapshot.app_owned_root.clone(),
            },
        )?;
        if permit.observation_only() {
            return Err(Error::Permission(
                "An existing detach can only be reconciled; it cannot dispatch again".into(),
            ));
        }
        let operation_id = permit.operation_id();
        let store = self.store;
        let result = permit.perform(|_| {
            self.verify(options)?;
            let execution = current_core(store, session)?;
            let lifecycle = WorkspaceLifecycleService::new(store);
            let registry = lifecycle.snapshot()?;
            let operation = lifecycle
                .operation(operation_id)?
                .ok_or_else(detach_integrity)?;
            if operation.phase != LifecyclePhase::Started
                || operation.core_instance != session.instance()
                || operation.core_generation != session.generation()
                || operation.observation_only
                || operation.requires_quiescence
                || !registry.active.contains_key(&operation_id)
            {
                return Err(Error::Permission(
                    "Detach lifecycle claim is not current".into(),
                ));
            }
            let guards = vec![
                enrollment_guard(command.volume_id, self.snapshot.enrollment_revision),
                ProjectionGuard {
                    key: workspace_lifecycle::KEY.into(),
                    expected_revision: registry.revision,
                },
                ProjectionGuard {
                    key: execution::KEY.into(),
                    expected_revision: execution.revision,
                },
                ProjectionGuard {
                    key: lifecycle_operation_key(operation_id),
                    expected_revision: operation.revision,
                },
            ];
            let mut intent_mount = self.snapshot.clone();
            intent_mount.revision = intent_mount
                .revision
                .checked_add(1)
                .ok_or_else(detach_integrity)?;
            intent_mount.phase = MountPhase::Intent;
            let request_digest = digest(&(&self.snapshot.app_owned_root, command))?;
            let record = ManagedDetachRecord {
                revision: 1,
                command_id: command.command_id.clone(),
                volume_id: command.volume_id,
                phase: ManagedDetachPhase::Intent,
                lifecycle_operation_id: operation_id,
                original_mount: self.snapshot.clone(),
                original_scope,
                observed_mount: None,
                core_instance: session.instance(),
                core_generation: session.generation(),
                execution_available: false,
                request_digest: request_digest.clone(),
            };
            let mount_state = Record {
                snapshot: intent_mount.clone(),
                digest: request_digest.clone(),
                active_command: Some(command.command_id.clone()),
            };
            // Identity is checked immediately before the short guarded commit. No native
            // observer or child creation runs while the dispatch gate is held.
            {
                let gate = store.dispatch_guard().map_err(persistence)?;
                self.verify_current(options)?;
                store
                    .commit_with_inventory_with_dispatch(
                        &gate,
                        &detach_key(&command.command_id),
                        0,
                        &detach_intent_id(&command.command_id),
                        &detach_value(&record)?,
                        &[detach_event("managedDetachIntent", &record)?],
                        &[ProjectionUpdate {
                            key: mount_key(command.volume_id),
                            expected_revision: command.expected_mount_revision,
                            value: detach_value(&mount_state)?,
                        }],
                        &guards,
                        &detach_inventory(command.volume_id)?,
                    )
                    .map_err(persistence)?;
            }
            let ManagedVolume { mount, root, .. } = self;
            // Our own mounted-directory descriptor must not make a non-force unmount busy.
            // The durable fence already excludes new managed writers and lifecycle effects.
            drop(root);
            let evidence = mount.detach_verified(options)?;
            validate_detached(&evidence.status)?;
            if evidence.status.id != command.volume_id
                || evidence.status.volume_uuid != record.original_mount.volume_uuid
            {
                return Err(detach_integrity());
            }
            let execution = current_core(store, session)?;
            let mut final_guards = guards;
            final_guards
                .iter_mut()
                .find(|guard| guard.key == execution::KEY)
                .expect("execution guard")
                .expected_revision = execution.revision;
            let mut observed = intent_mount;
            observed.revision = observed
                .revision
                .checked_add(1)
                .ok_or_else(detach_integrity)?;
            observed.phase = MountPhase::ObservedDetached;
            let state = Record {
                snapshot: observed.clone(),
                digest: request_digest,
                active_command: None,
            };
            let record = ManagedDetachRecord {
                revision: 2,
                phase: ManagedDetachPhase::ObservedDetached,
                observed_mount: Some(observed),
                ..record
            };
            let result = store.commit_with_inventory(
                &detach_key(&command.command_id),
                1,
                &command.command_id,
                &detach_value(&record)?,
                &[detach_event("managedDetachObserved", &record)?],
                &[ProjectionUpdate {
                    key: mount_key(command.volume_id),
                    expected_revision: command.expected_mount_revision + 1,
                    value: detach_value(&state)?,
                }],
                &final_guards,
                &detach_inventory(command.volume_id)?,
            );
            if let Err(error) = result {
                // Lost final acknowledgment can return only the exact immutable result.
                let saved = detach_record(store, command)?;
                if saved.as_ref().map(detach_value).transpose()? != Some(detach_value(&record)?) {
                    return Err(persistence(error));
                }
            }
            let evidence_digest = digest(&record)?;
            #[cfg(test)]
            before_settlement(store);
            Ok(((record, evidence), true, evidence_digest))
        })?;
        let (record, _native_lease) = result;
        Ok(ManagedDetachReceipt {
            record,
            lifecycle_settled: true,
            duplicate: false,
        })
    }
}
fn detach_inventory(volume: Uuid) -> Result<CommitInventory> {
    let attribution = volume_attribution(volume)?;
    let mut inventory = record_inventory(attribution.clone());
    inventory.companions.insert(mount_key(volume), attribution);
    Ok(inventory)
}
/// Historical status only. Calling this never detaches, settles an outer fence or reopens a mount.
pub fn managed_detach_receipt(
    store: &Store,
    session: &CoreSession,
    command: &DetachWorkspaceCommand,
) -> Result<Option<ManagedDetachReceipt>> {
    validate_detach_command(command)?;
    current_core(store, session)?;
    let Some(record) = detach_record(store, command)? else {
        return Ok(None);
    };
    let operation = WorkspaceLifecycleService::new(store)
        .operation(record.lifecycle_operation_id)?
        .ok_or_else(detach_integrity)?;
    let lifecycle_settled = operation.phase == LifecyclePhase::Settled
        && !operation.requires_quiescence
        && record.phase == ManagedDetachPhase::ObservedDetached
        && operation.evidence_digest == Some(digest(&record)?);
    if lifecycle_settled {
        WorkspaceLifecycleService::new(store).validate_native_settlement(&operation)?;
    }
    current_core(store, session)?;
    Ok(Some(ManagedDetachReceipt {
        record,
        lifecycle_settled,
        duplicate: true,
    }))
}
fn detach_record(
    store: &Store,
    command: &DetachWorkspaceCommand,
) -> Result<Option<ManagedDetachRecord>> {
    let Some(saved) = store
        .load_projection(&detach_key(&command.command_id))
        .map_err(persistence)?
    else {
        return Ok(None);
    };
    let record: ManagedDetachRecord =
        serde_json::from_value(saved.value.clone()).map_err(persistence)?;
    let (command_id, kind, revision) = match record.phase {
        ManagedDetachPhase::Intent => (
            detach_intent_id(&command.command_id),
            "managedDetachIntent",
            1,
        ),
        ManagedDetachPhase::ObservedDetached => {
            (command.command_id.clone(), "managedDetachObserved", 2)
        }
    };
    let proof = store
        .load_command_evidence(&detach_key(&command.command_id), &command_id)
        .map_err(persistence)?
        .ok_or_else(detach_integrity)?;
    if record.command_id != command.command_id
        || record.volume_id != command.volume_id
        || record.original_mount.volume_id != command.volume_id
        || record.original_mount.revision != command.expected_mount_revision
        || record.request_digest != digest(&(&record.original_mount.app_owned_root, command))?
        || record.execution_available
        || saved.revision != revision
        || record.revision != revision
        || proof.result.revision != revision
        || proof.projection != saved.value
        || proof.events.len() != 1
        || proof.events[0].kind != kind
        || proof.events[0].payload != saved.value
    {
        return Err(detach_integrity());
    }
    Ok(Some(record))
}
fn current_core(store: &Store, session: &CoreSession) -> Result<execution::ExecutionSnapshot> {
    let state = ExecutionAuthority::new(store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
    {
        return Err(Error::Permission("Detach belongs to a fenced core".into()));
    }
    Ok(state)
}
fn validate_detach_command(command: &DetachWorkspaceCommand) -> Result<()> {
    if command.command_id.is_empty()
        || command.command_id.len() > 128
        || !command.command_id.as_bytes()[0].is_ascii_alphanumeric()
        || !command
            .command_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
        || command.volume_id.is_nil()
        || command.expected_mount_revision == 0
        || command.expected_mount_revision > i64::MAX as u64 - 4
        || command.expected_lifecycle_revision > i64::MAX as u64 - 4
    {
        return Err(detach_integrity());
    }
    Ok(())
}
fn validate_detached(status: &VolumeStatus) -> Result<()> {
    if status.id.is_nil()
        || status.state != VolumeLifecycleState::Detached
        || status.pending_operation.is_some()
        || status.operation_id.is_some()
        || status.volume_uuid.as_ref().is_none_or(String::is_empty)
    {
        return Err(detach_integrity());
    }
    Ok(())
}
fn detach_key(command: &str) -> String {
    format!(
        "workspace.managed.detach.v1:{:x}",
        Sha256::digest(command.as_bytes())
    )
}
fn detach_intent_id(command: &str) -> String {
    format!("detach-intent.{:x}", Sha256::digest(command.as_bytes()))
}
fn lifecycle_operation_key(id: Uuid) -> String {
    format!("workspace.lifecycle-operation.v1.{id}")
}
fn detach_value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persistence)
}
fn detach_event(kind: &str, record: &ManagedDetachRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        "application:managed-workspaces",
        kind,
        detach_value(record)?,
    ))
}
fn detach_integrity() -> Error {
    Error::InvalidState("Managed detach identity or receipt is inconsistent".into())
}

#[cfg(test)]
type SettlementHook = Box<dyn FnOnce(&Store)>;
#[cfg(test)]
thread_local! { static SETTLEMENT_HOOK: std::cell::RefCell<Option<SettlementHook>> = const { std::cell::RefCell::new(None) }; }
#[cfg(test)]
fn before_settlement(store: &Store) {
    let hook = SETTLEMENT_HOOK.with(|slot| slot.borrow_mut().take());
    if let Some(hook) = hook {
        hook(store);
    }
}

#[cfg(test)]
#[path = "managed_workspace_detach_tests.rs"]
mod tests;
