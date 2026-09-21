//! Immutable first-intent facts. Boot changes are evidence only; no fence-release API exists.
use super::*;

/// Stored provenance is not authority. It must match the separate first-intent anchor and receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum LifecycleOrigin {
    Mutation(Box<MutationOrigin>),
    LegacyQuarantined {
        command_id: String,
        operation_id: Uuid,
        target: LifecycleTarget,
        previous_record_digest: Option<String>,
    },
    ObservationOnly {
        command_id: String,
        operation_id: Uuid,
        target: LifecycleTarget,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MutationOrigin {
    pub command_id: String,
    pub operation_id: Uuid,
    pub kind: LifecycleKind,
    pub operation_digest: String,
    pub target: LifecycleTarget,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub boot: BootSession,
    pub scope: Option<PhysicalScope>,
    pub volume_id: Option<Uuid>,
    pub volume_uuid: Option<String>,
    /// Exact first-intent target metadata references, not current native image verification.
    pub target_records: Vec<TargetRecordProvenance>,
    pub known_target: Option<KnownServiceTarget>,
    pub helper_scope: LifecycleHelperScope,
    /// No current wrapper supplies an independently qualified exact native helper profile.
    pub qualified_helper_profile: Option<String>,
    /// Pre-create identity may be absent. Stored metadata or an allocation cannot invent it.
    pub qualified_image_identity: Option<String>,
}
/// Known configured/held facts supplied by a trusted service wrapper. They do not prove the
/// current image inode, mounted UUID or helper containment and cannot authorize release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownServiceTarget {
    pub volume_id: Uuid,
    pub volume_uuid: Option<String>,
    pub app_root: std::path::PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetRecordProvenance {
    pub key: String,
    pub revision: u64,
    pub digest: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LifecycleHelperScope {
    StorageProvisioning,
    ManagedMount,
    ManagedPreparation,
    ManagedDetach,
    ManagedRuntimeProbe,
}
#[derive(Serialize, Deserialize)]
struct OriginAnchor {
    revision: u64,
    operation_id: Uuid,
    origin: LifecycleOrigin,
}

impl LifecycleOrigin {
    fn command_id(&self) -> &str {
        match self {
            Self::Mutation(origin) => &origin.command_id,
            Self::LegacyQuarantined { command_id, .. }
            | Self::ObservationOnly { command_id, .. } => command_id,
        }
    }
    fn identity(&self) -> (Uuid, &LifecycleTarget) {
        match self {
            Self::Mutation(origin) => (origin.operation_id, &origin.target),
            Self::LegacyQuarantined {
                operation_id,
                target,
                ..
            }
            | Self::ObservationOnly {
                operation_id,
                target,
                ..
            } => (*operation_id, target),
        }
    }
    pub fn is_quarantined(&self) -> bool {
        matches!(self, Self::LegacyQuarantined { .. })
    }
}

/// Local observation bound to one current core/record. No Clone/Deserialize and no release method.
/// A different boot does not prove persistent or restarted OS-service work has completed.
pub struct BootChangeObservation {
    operation_id: Uuid,
    operation_revision: u64,
    origin_digest: String,
    original: BootSession,
    current: BootSession,
    core_instance: Uuid,
    core_generation: u64,
}
impl BootChangeObservation {
    pub fn operation_id(&self) -> Uuid {
        self.operation_id
    }
    pub fn operation_revision(&self) -> u64 {
        self.operation_revision
    }
    pub fn origin_digest(&self) -> &str {
        &self.origin_digest
    }
}
impl WorkspaceLifecycleService<'_> {
    /// Kernel-observed evidence only. Same-boot and legacy unknown origins cannot construct it.
    pub fn observe_boot_change(
        &self,
        session: &CoreSession,
        id: Uuid,
    ) -> Result<BootChangeObservation> {
        current_execution(self.store, session)?;
        let record = self.operation(id)?.ok_or_else(integrity)?;
        if record.phase == LifecyclePhase::Settled {
            return Err(denied(
                "A settled operation has no uncertain boot transition",
            ));
        }
        let Some(LifecycleOrigin::Mutation(origin)) = &record.origin else {
            return Err(denied("Original mutation boot provenance is unavailable"));
        };
        let current = BootSession::observe()?;
        if current == origin.boot || !current.same_source(&origin.boot) {
            return Err(denied(
                "No qualified-source boot change was observed; uncertainty remains fenced",
            ));
        }
        Ok(BootChangeObservation {
            operation_id: id,
            operation_revision: record.revision,
            origin_digest: digest(origin)?,
            original: origin.boot.clone(),
            current,
            core_instance: session.instance(),
            core_generation: session.generation(),
        })
    }
    /// Rechecks correlation only; it cannot settle a lifecycle operation or release a writer.
    pub fn validate_boot_change(
        &self,
        session: &CoreSession,
        observation: &BootChangeObservation,
    ) -> Result<()> {
        current_execution(self.store, session)?;
        if observation.core_instance != session.instance()
            || observation.core_generation != session.generation()
        {
            return Err(denied("Boot observation belongs to another core"));
        }
        let current = self.observe_boot_change(session, observation.operation_id)?;
        if current.operation_revision != observation.operation_revision
            || current.origin_digest != observation.origin_digest
            || current.original != observation.original
            || current.current != observation.current
        {
            return Err(denied("Boot observation is stale"));
        }
        Ok(())
    }
}

pub(super) fn build_origin(
    store: &Store,
    state: &WorkspaceLifecycleSnapshot,
    session: &CoreSession,
    request: &LifecycleRequest,
    id: Uuid,
    existing: Option<&LifecycleRecord>,
    context: (bool, Option<&ServiceTargetContext>),
) -> Result<(
    LifecycleOrigin,
    Option<ProjectionUpdate>,
    Vec<ProjectionGuard>,
)> {
    let (legacy_uncertainty, target_context) = context;
    if let Some(context) = target_context {
        validate_target_context(context)?;
    }
    if let Some(existing) = existing {
        validate_repeated_target(existing, target_context)?;
    }
    if let Some(origin) = existing.and_then(|record| record.origin.as_ref()) {
        return Ok((origin.clone(), None, vec![]));
    }
    let mut guards = Vec::new();
    let origin = if legacy_uncertainty || existing.is_some() {
        LifecycleOrigin::LegacyQuarantined {
            command_id: request.command_id.clone(),
            operation_id: id,
            target: request.target.clone(),
            previous_record_digest: existing.map(digest).transpose()?,
        }
    } else if is_recovery(request.kind) {
        LifecycleOrigin::ObservationOnly {
            command_id: request.command_id.clone(),
            operation_id: id,
            target: request.target.clone(),
        }
    } else {
        let allocation = match &request.target {
            LifecycleTarget::Workspace { workspace_id } => state.allocations.get(workspace_id),
            LifecycleTarget::Volume { volume_id } => state
                .allocations
                .values()
                .find(|a| a.volume_id == *volume_id),
        };
        let volume_id = match request.target {
            LifecycleTarget::Volume { volume_id } => Some(volume_id),
            LifecycleTarget::Workspace { .. } => allocation
                .map(|a| a.volume_id)
                .or_else(|| target_context.map(|c| c.volume_id)),
        };
        if let Some(context) = target_context {
            if Some(context.volume_id) != volume_id
                || allocation.is_some_and(|a| {
                    context
                        .volume_uuid
                        .as_ref()
                        .is_some_and(|uuid| uuid != &a.volume_uuid)
                })
            {
                return Err(denied(
                    "Known lifecycle target conflicts with its allocation",
                ));
            }
        }
        let mut keys = Vec::new();
        if let Some(id) = volume_id {
            keys.push(format!("workspace.storage.volume.v1:{id}"));
            keys.push(format!("workspace.managed.mount.v1:{id}"));
        }
        if let LifecycleTarget::Workspace { workspace_id } = request.target {
            keys.push(format!("workspace.managed.repository.v1:{workspace_id}"));
        }
        let mut target_records = Vec::new();
        for key in keys {
            let stored = store.load_projection(&key).map_err(persistence)?;
            guards.push(ProjectionGuard {
                key: key.clone(),
                expected_revision: stored.as_ref().map_or(0, |r| r.revision),
            });
            if let Some(stored) = stored {
                target_records.push(TargetRecordProvenance {
                    key,
                    revision: stored.revision,
                    digest: digest(&stored.value)?,
                });
            }
        }
        LifecycleOrigin::Mutation(Box::new(MutationOrigin {
            command_id: request.command_id.clone(),
            operation_id: id,
            kind: request.kind,
            operation_digest: request.operation_digest.clone(),
            target: request.target.clone(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            boot: BootSession::observe()?,
            scope: target_scope(state, &request.target)?,
            volume_id,
            volume_uuid: allocation
                .map(|a| a.volume_uuid.clone())
                .or_else(|| target_context.and_then(|c| c.volume_uuid.clone())),
            target_records,
            known_target: target_context.map(|c| KnownServiceTarget {
                volume_id: c.volume_id,
                volume_uuid: c.volume_uuid.clone(),
                app_root: c.app_root.clone(),
            }),
            helper_scope: helper_scope(request.kind)?,
            qualified_helper_profile: None,
            qualified_image_identity: None,
        }))
    };
    let anchor = OriginAnchor {
        revision: 1,
        operation_id: id,
        origin: origin.clone(),
    };
    Ok((
        origin,
        Some(ProjectionUpdate {
            key: origin_key(id),
            expected_revision: 0,
            value: value(&anchor)?,
        }),
        guards,
    ))
}
pub(super) fn validate_origin(store: &Store, record: &LifecycleRecord) -> Result<()> {
    let stored = store
        .load_projection(&origin_key(record.operation_id))
        .map_err(persistence)?;
    let (origin, stored) = match (&record.origin, stored) {
        (None, None) => return Ok(()), // Legacy data remains fenced on subsequent recovery.
        (Some(origin), Some(stored)) => (origin, stored),
        _ => return Err(integrity()),
    };
    let anchor: OriginAnchor = serde_json::from_value(stored.value).map_err(persistence)?;
    if stored.revision != 1
        || anchor.revision != 1
        || anchor.operation_id != record.operation_id
        || anchor.origin != *origin
        || origin.identity() != (record.operation_id, &record.target)
    {
        return Err(integrity());
    }
    validate_command(origin.command_id())?;
    let receipt = store
        .load_command_projection(&operation_key(record.operation_id), origin.command_id())
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    let initial: LifecycleRecord = serde_json::from_value(receipt).map_err(persistence)?;
    if initial.operation_id != record.operation_id
        || initial.target != record.target
        || initial.phase != LifecyclePhase::Intent
        || initial.origin.as_ref() != Some(origin)
        || !valid_hash(&initial.request_digest)
    {
        return Err(integrity());
    }
    match origin {
        LifecycleOrigin::Mutation(origin) => {
            if let Some(context) = &origin.known_target {
                validate_target_context(&ServiceTargetContext {
                    volume_id: context.volume_id,
                    volume_uuid: context.volume_uuid.clone(),
                    app_root: context.app_root.clone(),
                })?;
                if Some(context.volume_id) != origin.volume_id {
                    return Err(integrity());
                }
            }
            if !origin.boot.valid()
                || !valid_hash(&origin.operation_digest)
                || origin.core_instance.is_nil()
                || origin.core_generation == 0
                || origin.kind != initial.kind
                || origin.operation_digest != initial.operation_digest
                || origin.core_instance != initial.core_instance
                || origin.core_generation != initial.core_generation
                || origin.helper_scope != helper_scope(origin.kind)?
                || origin.target_records.len() > 3
                || origin
                    .target_records
                    .iter()
                    .any(|r| r.revision == 0 || !valid_hash(&r.digest))
                || origin.qualified_helper_profile.is_some()
                || origin.qualified_image_identity.is_some()
            {
                return Err(integrity());
            }
        }
        LifecycleOrigin::LegacyQuarantined {
            previous_record_digest,
            ..
        } => {
            if !record.requires_quiescence
                || !record.observation_only
                || previous_record_digest
                    .as_ref()
                    .is_some_and(|digest| !valid_hash(digest))
            {
                return Err(integrity());
            }
        }
        LifecycleOrigin::ObservationOnly { .. } => {
            if !record.observation_only || record.requires_quiescence {
                return Err(integrity());
            }
        }
    }
    Ok(())
}
fn helper_scope(kind: LifecycleKind) -> Result<LifecycleHelperScope> {
    match kind {
        LifecycleKind::Provision => Ok(LifecycleHelperScope::StorageProvisioning),
        LifecycleKind::Mount => Ok(LifecycleHelperScope::ManagedMount),
        LifecycleKind::Prepare => Ok(LifecycleHelperScope::ManagedPreparation),
        LifecycleKind::Detach => Ok(LifecycleHelperScope::ManagedDetach),
        LifecycleKind::RuntimeProbe => Ok(LifecycleHelperScope::ManagedRuntimeProbe),
        _ => Err(integrity()),
    }
}
fn origin_key(id: Uuid) -> String {
    format!("workspace.lifecycle-origin.v1.{id}")
}

pub(super) fn validate_target_context(context: &ServiceTargetContext) -> Result<()> {
    if context.volume_id.is_nil()
        || !context.app_root.is_absolute()
        || context.app_root.as_os_str().len() > 4096
        || context
            .app_root
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || context.volume_uuid.as_ref().is_some_and(|uuid| {
            uuid.is_empty() || uuid.len() > 128 || uuid.chars().any(char::is_control)
        })
    {
        return Err(denied("Known lifecycle target context is invalid"));
    }
    Ok(())
}
pub(super) fn validate_repeated_target(
    record: &LifecycleRecord,
    context: Option<&ServiceTargetContext>,
) -> Result<()> {
    let (Some(LifecycleOrigin::Mutation(origin)), Some(context)) = (&record.origin, context) else {
        return Ok(());
    };
    validate_target_context(context)?;
    if origin.volume_id.is_some_and(|id| id != context.volume_id)
        || origin
            .volume_uuid
            .as_ref()
            .is_some_and(|uuid| context.volume_uuid.as_ref().is_some_and(|new| new != uuid))
        || origin.known_target.as_ref().is_some_and(|old| {
            old.app_root != context.app_root || old.volume_id != context.volume_id
        })
    {
        return Err(denied(
            "Original lifecycle target identity cannot be replaced on retry",
        ));
    }
    Ok(())
}
