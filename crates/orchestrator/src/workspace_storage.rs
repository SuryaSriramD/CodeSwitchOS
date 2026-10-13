//! Dedicated volume-key enrollment and durable provisioning. Trusted Rust APIs only; no execution admission.

use crate::{service::CoordinatorService, Actor, Error, Result};
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, InventoryResource,
    InventoryResourceKind, NewEvent, Store,
};
use codeswitch_workspace::{
    VolumeLifecycleState, VolumeOperationOptions, VolumeReconciliation, VolumeStatus,
    WorkspaceVolume,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub const VOLUME_KEYCHAIN_SERVICE: &str = "dev.codeswitchos.desktop.workspace-volume";
const EVENTS_SCOPE: &str = "application:workspace-storage";
// In addition to the host's lifetime cross-process app lock, serialize separate service/Store handles.
static PROVISIONING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceStorageCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub actor: Actor,
    pub operation: WorkspaceStorageOperation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WorkspaceStorageOperation {
    Provision { volume_id: Uuid, size_mib: u64 },
    Recover { volume_id: Uuid },
}
impl WorkspaceStorageOperation {
    fn volume_id(&self) -> Uuid {
        match self {
            Self::Provision { volume_id, .. } | Self::Recover { volume_id } => *volume_id,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceStoragePhase {
    EnrollmentIntent,
    KeyReady,
    CreateIntent,
    Ready,
    ReconciliationRequired,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceStorageBlockage {
    KeyMissing,
    KeyUnavailable,
    KeyChanged,
    ExistingVolumeWithoutEnrollment,
    VolumeUnavailable,
    CreationOutcomeUncertain,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceStorageSnapshot {
    pub revision: u64,
    pub volume_id: Uuid,
    pub app_owned_root: PathBuf,
    pub size_mib: u64,
    pub phase: WorkspaceStoragePhase,
    pub key_enrolled: bool,
    pub creation_may_have_started: bool,
    pub volume_state: Option<VolumeLifecycleState>,
    pub volume_uuid: Option<String>,
    pub blockage: Option<WorkspaceStorageBlockage>,
    /// Storage readiness never qualifies a provider/runtime or grants a workspace writer lease.
    pub execution_eligible: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActiveCommand {
    id: String,
    digest: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredState {
    snapshot: WorkspaceStorageSnapshot,
    // A domain-separated fingerprint binds the enrolled random app key; key bytes are never serialized.
    binding_fingerprint: Option<String>,
    create_intent_recorded: bool,
    active_command: Option<ActiveCommand>,
    last_command_digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyVaultFailure {
    Missing,
    Unavailable,
}

/// Backend implementations are trusted application code, never deserialized or accepted from IPC.
pub trait WorkspaceKeyVault: Send + Sync {
    fn volume_key(
        &self,
        service: &str,
        account: &str,
        create_if_missing: bool,
    ) -> std::result::Result<Zeroizing<[u8; 32]>, KeyVaultFailure>;
}

#[derive(Debug, Clone)]
pub enum VolumeSlot {
    Vacant,
    Owned(VolumeStatus),
    OccupiedOrUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeBackendFailure {
    Unavailable,
    Uncertain,
}

/// Only application-owned roots/images may be inspected. No arbitrary device detach operation exists here.
pub trait WorkspaceVolumeBackend: Send + Sync {
    fn inspect_slot(
        &self,
        app_root: &Path,
        volume_id: Uuid,
    ) -> std::result::Result<VolumeSlot, VolumeBackendFailure>;
    fn create(
        &self,
        app_root: &Path,
        volume_id: Uuid,
        size_mib: u64,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeStatus, VolumeBackendFailure>;
    fn reconcile(
        &self,
        app_root: &Path,
        volume_id: Uuid,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeReconciliation, VolumeBackendFailure>;
}

pub struct MacWorkspaceKeyVault;
impl WorkspaceKeyVault for MacWorkspaceKeyVault {
    fn volume_key(
        &self,
        service: &str,
        account: &str,
        create_if_missing: bool,
    ) -> std::result::Result<Zeroizing<[u8; 32]>, KeyVaultFailure> {
        let valid_account = account
            .strip_prefix("volume-v1:")
            .and_then(|id| Uuid::parse_str(id).ok())
            .is_some_and(|id| volume_key_account(id) == account);
        if service != VOLUME_KEYCHAIN_SERVICE || !valid_account {
            return Err(KeyVaultFailure::Unavailable);
        }
        codeswitch_storage::app_key(service, account, create_if_missing)
            .map(Zeroizing::new)
            .map_err(|error| {
                if matches!(error, codeswitch_storage::Error::KeyMissing) {
                    KeyVaultFailure::Missing
                } else {
                    KeyVaultFailure::Unavailable
                }
            })
    }
}

pub struct ApfsWorkspaceVolumeBackend;
impl WorkspaceVolumeBackend for ApfsWorkspaceVolumeBackend {
    fn inspect_slot(
        &self,
        app_root: &Path,
        volume_id: Uuid,
    ) -> std::result::Result<VolumeSlot, VolumeBackendFailure> {
        match fs::symlink_metadata(app_root) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(VolumeSlot::Vacant)
            }
            Err(_) => return Err(VolumeBackendFailure::Unavailable),
            Ok(_) => WorkspaceVolume::validate_root(app_root)
                .map_err(|_| VolumeBackendFailure::Unavailable)?,
        }
        match fs::symlink_metadata(app_root.join(volume_id.to_string())) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(VolumeSlot::Vacant),
            Err(_) => Err(VolumeBackendFailure::Unavailable),
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                Ok(match WorkspaceVolume::status(app_root, volume_id) {
                    Ok(status) => VolumeSlot::Owned(status),
                    Err(_) => VolumeSlot::OccupiedOrUnknown,
                })
            }
            Ok(_) => Ok(VolumeSlot::OccupiedOrUnknown),
        }
    }

    fn create(
        &self,
        app_root: &Path,
        volume_id: Uuid,
        size_mib: u64,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeStatus, VolumeBackendFailure> {
        match fs::symlink_metadata(app_root) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                WorkspaceVolume::initialize_root(app_root).map_err(volume_failure)?
            }
            Err(_) => return Err(VolumeBackendFailure::Unavailable),
            Ok(_) => WorkspaceVolume::validate_root(app_root).map_err(volume_failure)?,
        }
        let volume =
            WorkspaceVolume::create_with_options(app_root, volume_id, size_mib, key, options)
                .map_err(volume_failure)?;
        Ok(volume.durable_status())
    }

    fn reconcile(
        &self,
        app_root: &Path,
        volume_id: Uuid,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeReconciliation, VolumeBackendFailure> {
        WorkspaceVolume::reconcile_with_options(app_root, volume_id, options)
            .map_err(volume_failure)
    }
}

fn volume_failure(error: codeswitch_workspace::Error) -> VolumeBackendFailure {
    if matches!(
        error,
        codeswitch_workspace::Error::ReconciliationRequired
            | codeswitch_workspace::Error::HelperInterrupted(_)
    ) {
        VolumeBackendFailure::Uncertain
    } else {
        VolumeBackendFailure::Unavailable
    }
}

/// The host must hold its cross-process application lock for this service's entire lifetime.
/// No call here mounts a volume, exposes a workspace to a provider, or changes execution eligibility.
pub struct WorkspaceStorageService<'a, K = MacWorkspaceKeyVault, V = ApfsWorkspaceVolumeBackend> {
    store: &'a Store,
    app_root: PathBuf,
    keys: K,
    volumes: V,
}

impl CoordinatorService {
    pub fn workspace_storage(
        &self,
        app_owned_root: impl AsRef<Path>,
    ) -> Result<WorkspaceStorageService<'_>> {
        WorkspaceStorageService::with_backends(
            &self.store,
            app_owned_root,
            MacWorkspaceKeyVault,
            ApfsWorkspaceVolumeBackend,
        )
    }

    pub fn workspace_storage_with_backends<K: WorkspaceKeyVault, V: WorkspaceVolumeBackend>(
        &self,
        app_owned_root: impl AsRef<Path>,
        keys: K,
        volumes: V,
    ) -> Result<WorkspaceStorageService<'_, K, V>> {
        WorkspaceStorageService::with_backends(&self.store, app_owned_root, keys, volumes)
    }
}

impl<'a, K: WorkspaceKeyVault, V: WorkspaceVolumeBackend> WorkspaceStorageService<'a, K, V> {
    pub fn with_backends(
        store: &'a Store,
        app_owned_root: impl AsRef<Path>,
        keys: K,
        volumes: V,
    ) -> Result<Self> {
        let path = app_owned_root.as_ref();
        let parent = path.parent().ok_or_else(|| {
            Error::InvalidInput("An application-owned absolute root is required".into())
        })?;
        if !path.is_absolute()
            || path.file_name().is_none()
            || path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(Error::InvalidInput(
                "An application-owned absolute root is required".into(),
            ));
        }
        let parent = parent.canonicalize().map_err(persistence)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if fs::metadata(&parent)
                .map_err(persistence)?
                .permissions()
                .mode()
                & 0o077
                != 0
            {
                return Err(Error::Permission(
                    "Workspace storage parent must be private to the application user".into(),
                ));
            }
        }
        let app_root = parent.join(path.file_name().unwrap());
        if let Ok(metadata) = fs::symlink_metadata(&app_root) {
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(Error::InvalidInput(
                    "Workspace root must be a real app-owned directory".into(),
                ));
            }
        }
        Ok(Self {
            store,
            app_root,
            keys,
            volumes,
        })
    }

    pub fn snapshot(&self, volume_id: Uuid) -> Result<Option<WorkspaceStorageSnapshot>> {
        self.load(volume_id)
            .map(|value| value.map(|state| state.snapshot))
    }

    pub(crate) fn app_root(&self) -> &Path {
        &self.app_root
    }

    /// Retrieve only the already-enrolled key. Mounting never enrolls or replaces a key.
    pub(crate) fn existing_verified_key(
        &self,
        volume_id: Uuid,
        expected_revision: u64,
    ) -> Result<(WorkspaceStorageSnapshot, Zeroizing<[u8; 32]>)> {
        let state = self.load(volume_id)?.ok_or_else(|| {
            Error::InvalidState("Workspace volume has no durable enrollment".into())
        })?;
        if state.snapshot.revision != expected_revision {
            return Err(Error::StaleRevision {
                expected: expected_revision,
                actual: state.snapshot.revision,
            });
        }
        if state.snapshot.phase != WorkspaceStoragePhase::Ready
            || !state.create_intent_recorded
            || !state.snapshot.key_enrolled
            || state.snapshot.blockage.is_some()
        {
            return Err(Error::InvalidState(
                "Workspace volume enrollment requires recovery".into(),
            ));
        }
        let key = self
            .keys
            .volume_key(
                VOLUME_KEYCHAIN_SERVICE,
                &volume_key_account(volume_id),
                false,
            )
            .map_err(|_| {
                Error::InvalidState("The existing workspace volume key is unavailable".into())
            })?;
        let mut hash = Sha256::new();
        hash.update(b"CodeSwitchOS/workspace-volume-key/v1\0");
        hash.update(key.as_ref());
        if state.binding_fingerprint.as_deref() != Some(format!("{:x}", hash.finalize()).as_str()) {
            return Err(Error::InvalidState(
                "The enrolled workspace volume key changed".into(),
            ));
        }
        Ok((state.snapshot, key))
    }

    pub fn execute(
        &self,
        session: &crate::execution::CoreSession,
        command: &WorkspaceStorageCommand,
        options: &VolumeOperationOptions,
    ) -> Result<WorkspaceStorageSnapshot> {
        validate_command(command)?;
        if options.timeout.is_zero()
            || options.timeout > std::time::Duration::from_secs(300)
            || !(1..=16 * 1024 * 1024).contains(&options.max_output_bytes)
            || options.cancellation.is_cancelled()
        {
            return Err(Error::InvalidInput(
                "Workspace helper options are invalid or cancelled".into(),
            ));
        }
        let _operation_lock = PROVISIONING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let volume_id = command.operation.volume_id();
        let digest = fingerprint(&(&self.app_root, command))?;
        if let Some(previous) =
            self.receipt(&projection_key(volume_id), &command.command_id, &digest)?
        {
            // Saved metadata only: no key, helper, mount or execution capability is returned.
            crate::workspace_lifecycle::WorkspaceLifecycleService::new(self.store)
                .validate_core(session)?;
            return Ok(previous.snapshot);
        }
        let actual = self.snapshot(volume_id)?.map_or(0, |state| state.revision);
        if actual != command.expected_revision {
            return Err(Error::StaleRevision {
                expected: command.expected_revision,
                actual,
            });
        }
        let kind = match command.operation {
            WorkspaceStorageOperation::Provision { .. } => {
                crate::workspace_lifecycle::LifecycleKind::Provision
            }
            WorkspaceStorageOperation::Recover { .. } => {
                crate::workspace_lifecycle::LifecycleKind::RecoverStorage
            }
        };
        let permit = crate::workspace_lifecycle::service_permit_for_command_with_target(
            self.store,
            session,
            crate::workspace_lifecycle::LifecycleTarget::Volume { volume_id },
            kind,
            &command.command_id,
            &(&self.app_root, command),
            self.load(volume_id)?.is_some_and(|state| {
                state.active_command.is_some()
                    || matches!(
                        state.snapshot.phase,
                        WorkspaceStoragePhase::CreateIntent
                            | WorkspaceStoragePhase::ReconciliationRequired
                    )
            }),
            &crate::workspace_lifecycle::ServiceTargetContext {
                volume_id,
                volume_uuid: self
                    .snapshot(volume_id)?
                    .and_then(|state| state.volume_uuid),
                app_root: self.app_root.clone(),
            },
        )?;
        permit.perform(|observation_only| {
            let result = self.execute_unfenced(command, options, observation_only)?;
            let settled = result.phase == WorkspaceStoragePhase::Ready && result.blockage.is_none();
            let evidence = fingerprint(&result)?;
            Ok((result, settled, evidence))
        })
    }

    fn execute_unfenced(
        &self,
        command: &WorkspaceStorageCommand,
        options: &VolumeOperationOptions,
        observation_only: bool,
    ) -> Result<WorkspaceStorageSnapshot> {
        validate_command(command)?;
        if options.timeout.is_zero()
            || options.timeout > std::time::Duration::from_secs(300)
            || !(1..=16 * 1024 * 1024).contains(&options.max_output_bytes)
        {
            return Err(Error::InvalidInput(
                "Workspace helper budget is invalid".into(),
            ));
        }
        // A panic can interrupt external work; recover the mutex and consult durable intent instead of retrying effects.
        if options.cancellation.is_cancelled() {
            return Err(Error::InvalidState(
                "Workspace provisioning was cancelled before admission".into(),
            ));
        }
        let volume_id = command.operation.volume_id();
        let projection = projection_key(volume_id);
        let digest = fingerprint(&(&self.app_root, command))?;
        if let Some(previous) = self.receipt(&projection, &command.command_id, &digest)? {
            return Ok(previous.snapshot);
        }
        let admission_id = internal_command(&command.command_id, "admission");
        let admitted = self.receipt(&projection, &admission_id, &digest)?.is_some();
        let existing = self.load(volume_id)?;
        let mut state =
            if admitted {
                let state = existing.ok_or_else(|| {
                    Error::Persistence("Provisioning intent lost its projection".into())
                })?;
                if !state.active_command.as_ref().is_some_and(|active| {
                    active.id == command.command_id && active.digest == digest
                }) {
                    return Err(Error::InvalidState(
                        "This interrupted command was superseded; use current state".into(),
                    ));
                }
                state
            } else {
                let revision = existing.as_ref().map_or(0, |state| state.snapshot.revision);
                if revision != command.expected_revision {
                    return Err(Error::StaleRevision {
                        expected: command.expected_revision,
                        actual: revision,
                    });
                }
                let mut state = match (&command.operation, existing) {
                    (
                        WorkspaceStorageOperation::Provision {
                            volume_id,
                            size_mib,
                        },
                        None,
                    ) => StoredState {
                        snapshot: WorkspaceStorageSnapshot {
                            revision: 0,
                            volume_id: *volume_id,
                            app_owned_root: self.app_root.clone(),
                            size_mib: *size_mib,
                            phase: WorkspaceStoragePhase::EnrollmentIntent,
                            key_enrolled: false,
                            creation_may_have_started: false,
                            volume_state: None,
                            volume_uuid: None,
                            blockage: None,
                            execution_eligible: false,
                        },
                        binding_fingerprint: None,
                        create_intent_recorded: false,
                        active_command: None,
                        last_command_digest: digest.clone(),
                    },
                    (WorkspaceStorageOperation::Recover { .. }, Some(state)) => state,
                    (WorkspaceStorageOperation::Provision { .. }, Some(_)) => {
                        return Err(Error::InvalidState(
                            "Volume enrollment already exists; recover its current state".into(),
                        ))
                    }
                    (WorkspaceStorageOperation::Recover { .. }, None) => {
                        return Err(Error::InvalidState(
                            "No durable enrollment exists for this volume".into(),
                        ))
                    }
                };
                state.active_command = Some(ActiveCommand {
                    id: command.command_id.clone(),
                    digest: digest.clone(),
                });
                state.snapshot.blockage = None;
                state.last_command_digest = digest.clone();
                self.commit(
                    &mut state,
                    &admission_id,
                    "workspace.storage.enrollmentIntent",
                )?;
                state
            };
        self.advance(&mut state, command, options, observation_only)?;
        state.active_command = None;
        state.last_command_digest = digest;
        self.commit(
            &mut state,
            &command.command_id,
            "workspace.storage.commandCompleted",
        )?;
        Ok(state.snapshot)
    }

    fn advance(
        &self,
        state: &mut StoredState,
        command: &WorkspaceStorageCommand,
        options: &VolumeOperationOptions,
        observation_only: bool,
    ) -> Result<()> {
        let id = state.snapshot.volume_id;
        if state.snapshot.creation_may_have_started && !state.create_intent_recorded {
            return self.block(
                state,
                WorkspaceStorageBlockage::ExistingVolumeWithoutEnrollment,
            );
        }
        // Physical absence is required before key creation. An unknown/symlinked/existing slot cannot enroll a replacement.
        if state.binding_fingerprint.is_none() {
            match self.volumes.inspect_slot(&self.app_root, id) {
                Ok(VolumeSlot::Vacant) if !state.snapshot.creation_may_have_started => {}
                Ok(_) => {
                    state.snapshot.creation_may_have_started = true;
                    return self.block(
                        state,
                        WorkspaceStorageBlockage::ExistingVolumeWithoutEnrollment,
                    );
                }
                Err(_) => return self.block(state, WorkspaceStorageBlockage::VolumeUnavailable),
            }
        }
        let create_key = !observation_only
            && state.binding_fingerprint.is_none()
            && !state.snapshot.creation_may_have_started
            && !state.create_intent_recorded;
        let key =
            match self
                .keys
                .volume_key(VOLUME_KEYCHAIN_SERVICE, &volume_key_account(id), create_key)
            {
                Ok(key) => key,
                Err(KeyVaultFailure::Missing) => {
                    return self.block(state, WorkspaceStorageBlockage::KeyMissing)
                }
                Err(KeyVaultFailure::Unavailable) => {
                    return self.block(state, WorkspaceStorageBlockage::KeyUnavailable)
                }
            };
        let mut hash = Sha256::new();
        hash.update(b"CodeSwitchOS/workspace-volume-key/v1\0");
        hash.update(key.as_ref());
        let binding = format!("{:x}", hash.finalize());
        if state
            .binding_fingerprint
            .as_ref()
            .is_some_and(|expected| expected != &binding)
        {
            return self.block(state, WorkspaceStorageBlockage::KeyChanged);
        }
        if state.binding_fingerprint.is_none() {
            state.binding_fingerprint = Some(binding);
            state.snapshot.key_enrolled = true;
            state.snapshot.phase = WorkspaceStoragePhase::KeyReady;
            self.commit(
                state,
                &internal_command(&command.command_id, "key-ready"),
                "workspace.storage.keyReady",
            )?;
        }
        if state.create_intent_recorded || observation_only {
            // Re-entering after a create intent always observes/reconciles; never issue another create.
            return self.recover_volume(state, options);
        }
        match self.volumes.inspect_slot(&self.app_root, id) {
            Ok(VolumeSlot::Vacant) => {}
            Ok(_) => {
                state.snapshot.creation_may_have_started = true;
                return self.block(
                    state,
                    WorkspaceStorageBlockage::ExistingVolumeWithoutEnrollment,
                );
            }
            Err(_) => return self.block(state, WorkspaceStorageBlockage::VolumeUnavailable),
        }
        state.snapshot.creation_may_have_started = true;
        state.create_intent_recorded = true;
        state.snapshot.phase = WorkspaceStoragePhase::CreateIntent;
        self.commit(
            state,
            &internal_command(&command.command_id, "create-intent"),
            "workspace.storage.createIntent",
        )?;
        match self
            .volumes
            .create(&self.app_root, id, state.snapshot.size_mib, &key, options)
        {
            Ok(status) if valid_ready_status(id, &status) => self.ready(state, &status),
            Ok(_) | Err(_) => self.block(state, WorkspaceStorageBlockage::CreationOutcomeUncertain),
        }
    }

    fn recover_volume(
        &self,
        state: &mut StoredState,
        options: &VolumeOperationOptions,
    ) -> Result<()> {
        let id = state.snapshot.volume_id;
        match self.volumes.inspect_slot(&self.app_root, id) {
            Ok(VolumeSlot::Owned(_)) => {}
            Ok(_) | Err(_) => {
                return self.block(state, WorkspaceStorageBlockage::CreationOutcomeUncertain)
            }
        }
        match self.volumes.reconcile(&self.app_root, id, options) {
            Ok(report) if report.settled && valid_ready_status(id, &report.status) => {
                self.ready(state, &report.status)
            }
            Ok(_) | Err(_) => self.block(state, WorkspaceStorageBlockage::CreationOutcomeUncertain),
        }
    }

    fn ready(&self, state: &mut StoredState, status: &VolumeStatus) -> Result<()> {
        state.snapshot.phase = WorkspaceStoragePhase::Ready;
        state.snapshot.volume_state = Some(status.state);
        state.snapshot.volume_uuid = status.volume_uuid.clone();
        state.snapshot.blockage = None;
        Ok(())
    }

    fn block(&self, state: &mut StoredState, blockage: WorkspaceStorageBlockage) -> Result<()> {
        if state.snapshot.creation_may_have_started {
            state.snapshot.phase = WorkspaceStoragePhase::ReconciliationRequired;
        }
        state.snapshot.blockage = Some(blockage);
        Ok(())
    }

    fn load(&self, volume_id: Uuid) -> Result<Option<StoredState>> {
        let Some(record) = self
            .store
            .load_projection(&projection_key(volume_id))
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let state: StoredState = serde_json::from_value(record.value).map_err(persistence)?;
        if state.snapshot.revision != record.revision
            || state.snapshot.volume_id != volume_id
            || state.snapshot.app_owned_root != self.app_root
            || state.snapshot.execution_eligible
            || state.snapshot.key_enrolled != state.binding_fingerprint.is_some()
            || (state.create_intent_recorded && !state.snapshot.creation_may_have_started)
        {
            return Err(Error::Persistence(
                "Workspace enrollment identity or revision is inconsistent".into(),
            ));
        }
        Ok(Some(state))
    }

    fn receipt(
        &self,
        projection: &str,
        command_id: &str,
        digest: &str,
    ) -> Result<Option<StoredState>> {
        let Some(value) = self
            .store
            .load_command_projection(projection, command_id)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let state: StoredState = serde_json::from_value(value).map_err(persistence)?;
        if state.last_command_digest != digest {
            return Err(Error::InvalidInput(
                "Workspace command ID was reused for different input".into(),
            ));
        }
        Ok(Some(state))
    }

    fn commit(&self, state: &mut StoredState, command_id: &str, kind: &str) -> Result<()> {
        let expected = state.snapshot.revision;
        state.snapshot.revision = expected
            .checked_add(1)
            .ok_or_else(|| Error::InvalidInput("Workspace revision exhausted".into()))?;
        let value = serde_json::to_value(&state).map_err(persistence)?;
        let event = NewEvent::new(
            EVENTS_SCOPE,
            kind,
            serde_json::json!({"volumeId":state.snapshot.volume_id,"revision":state.snapshot.revision,
            "phase":state.snapshot.phase,"blockage":state.snapshot.blockage,"executionEligible":false}),
        );
        // The enrolled volume is shared application custody. This exact native
        // record identity does not prove physical reachability or cleanup rights.
        let attribution = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![InventoryResource {
                kind: InventoryResourceKind::ManagedResource,
                identity: projection_key(state.snapshot.volume_id),
                bytes: None,
            }],
        };
        let inventory = CommitInventory {
            primary: attribution.clone(),
            command: attribution.clone(),
            companions: Default::default(),
            events: vec![attribution],
        };
        if let Err(error) = self.store.commit_with_inventory(
            &projection_key(state.snapshot.volume_id),
            expected,
            command_id,
            &value,
            &[event],
            &[],
            &[],
            &inventory,
        ) {
            state.snapshot.revision = expected;
            return Err(match error {
                codeswitch_storage::Error::RevisionConflict { expected, actual } => {
                    Error::StaleRevision { expected, actual }
                }
                other => persistence(other),
            });
        }
        Ok(())
    }
}

pub fn volume_key_account(volume_id: Uuid) -> String {
    format!("volume-v1:{volume_id}")
}
fn projection_key(volume_id: Uuid) -> String {
    format!("workspace.storage.volume.v1:{volume_id}")
}
fn internal_command(command_id: &str, stage: &str) -> String {
    format!(
        "_workspace-storage:{:x}:{stage}",
        Sha256::digest(command_id.as_bytes())
    )
}
fn fingerprint(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
fn valid_ready_status(id: Uuid, status: &VolumeStatus) -> bool {
    status.id == id
        && status.pending_operation.is_none()
        && status.operation_id.is_none()
        && matches!(
            status.state,
            VolumeLifecycleState::Detached | VolumeLifecycleState::Mounted
        )
}
fn validate_command(command: &WorkspaceStorageCommand) -> Result<()> {
    let id = &command.command_id;
    if id.is_empty()
        || id.len() > 128
        || !id.as_bytes()[0].is_ascii_alphanumeric()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
        || command.expected_revision > i64::MAX as u64 - 8
    {
        return Err(Error::InvalidInput(
            "Workspace command ID/revision is invalid".into(),
        ));
    }
    if !matches!(command.actor, Actor::User) {
        return Err(Error::Permission(
            "Workspace key enrollment and provisioning require the local user".into(),
        ));
    }
    if let WorkspaceStorageOperation::Provision { size_mib, .. } = command.operation {
        if !(128..=1_048_576).contains(&size_mib) {
            return Err(Error::InvalidInput(
                "Workspace volume size must be 128 MiB..1 TiB".into(),
            ));
        }
    }
    Ok(())
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
