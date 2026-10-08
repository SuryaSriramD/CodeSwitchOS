//! Fixed physical preparation and explicit positive/restricted canary execution.
//! No model turns, qualification, reconciliation or release.
#[path = "experiment_configuration.rs"]
mod configuration;
#[path = "experiment_execution_intent.rs"]
mod execution_intent;
#[path = "experiment_metadata.rs"]
mod metadata;
#[path = "experiment_positive_control.rs"]
mod positive_control;
#[path = "experiment_restricted_canary.rs"]
mod restricted_canary;
use super::*;
use codeswitch_storage::experiment_key::{
    ExperimentKeyAbandonment, ExperimentKeyBinding, ExperimentKeyCompletion,
    ExperimentKeyEnrollment, ExperimentKeyStatus, FreshExperimentKey,
};
use codeswitch_workspace::{
    BoundaryCanariesV1, ExperimentRootObservation, ExperimentVolumeRoot,
    ExperimentVolumeRootFailure, HeldQualificationDirectory, HeldQualificationParent,
    MaterializedQualificationFixture, MountedVolume, RetainedVolumeFailure, VolumeLifecycleState,
    VolumeOperationOptions, VolumeStatus, WorkspaceVolume,
};
pub use configuration::{
    ExperimentConfigurationBinding, ExperimentConfigurationCommand, ExperimentConfigurationHistory,
    ExperimentConfigurationPaths, ExperimentConfigurationPhase, ExperimentConfigurationProfile,
    ExperimentConfigurationRecord, ExperimentConfigurationRule, ExperimentPreparationSource,
};
pub use execution_intent::{
    ExperimentExecutionBinding, ExperimentExecutionContext, ExperimentExecutionFrame,
    ExperimentExecutionIntentHistory, ExperimentExecutionIntentPhase,
    ExperimentExecutionIntentRecord, ExperimentExecutionIntentRequest, ExperimentExecutionLaunch,
    ExperimentExecutionLimits, ExperimentExecutionMeasurement, ExperimentExecutionReceiptSource,
    ExperimentExecutionSource,
};
pub use metadata::{
    ExperimentMetadataBinding, ExperimentMetadataFailure, ExperimentMetadataHistory,
    ExperimentMetadataLaunchClaim, ExperimentMetadataObservation, ExperimentMetadataPhase,
    ExperimentMetadataRecord, ExperimentMetadataRequest, ExperimentMetadataStage,
};
pub use positive_control::{
    ExperimentPositiveControlBinding, ExperimentPositiveControlFailure,
    ExperimentPositiveControlHistory, ExperimentPositiveControlObservation,
    ExperimentPositiveControlPhase, ExperimentPositiveControlRecord,
    ExperimentPositiveControlRequest,
};
pub use restricted_canary::{
    ExperimentRestrictedCanaryBinding, ExperimentRestrictedCanaryFailure,
    ExperimentRestrictedCanaryHistory, ExperimentRestrictedCanaryObservation,
    ExperimentRestrictedCanaryPhase, ExperimentRestrictedCanaryRecord,
    ExperimentRestrictedCanaryRequest, ExperimentRestrictedEofReceipt,
    ExperimentRestrictedInputChunk, ExperimentRestrictedInputReceipt,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

const TOTAL_BUDGET: Duration = Duration::from_secs(60);
const KEY_BUDGET: Duration = Duration::from_secs(10);
const KEY_POLL: Duration = Duration::from_millis(10);

/// Trusted application-owner inputs only, never a renderer DTO or authority.
/// Production startup supplies sealed leases. The legacy File constructor is
/// separate and cannot create original typed backup ownership.
pub struct NativeExperimentResources {
    directory: PathBuf,
    application_lock: Arc<ApplicationKeepalive>,
}
enum ApplicationKeepalive {
    Retained {
        selected: Option<codeswitch_storage::RetainedApplicationLockLease>,
        base: codeswitch_storage::RetainedApplicationLockLease,
    },
    Legacy(File),
}

impl NativeExperimentResources {
    /// No IO or effects. The original journal owner retains these inputs even
    /// if its first intent cannot be persisted. Validation occurs before effects.
    pub fn from_application_owner(directory: PathBuf, application_lock: File) -> Self {
        Self {
            directory,
            application_lock: Arc::new(ApplicationKeepalive::Legacy(application_lock)),
        }
    }
    /// Retain both original base selection and selected-store custody without
    /// exposing an unlock-capable descriptor to the experiment or key worker.
    pub fn from_retained_application_owner(
        directory: PathBuf,
        base: codeswitch_storage::RetainedApplicationLockLease,
        selected: Option<codeswitch_storage::RetainedApplicationLockLease>,
    ) -> Self {
        Self {
            directory,
            application_lock: Arc::new(ApplicationKeepalive::Retained { selected, base }),
        }
    }
}

/// Path-free, in-memory observations from this original owner. These are not
/// durable receipts, qualification, capacity allocation or execution authority.
#[derive(Debug, Clone)]
pub struct NativeExperimentFacts {
    pub identity: ExperimentEffectIdentity,
    pub host_available_bytes: Option<u64>,
    pub key: Option<ExperimentKeyStatus>,
    pub root: Option<ExperimentRootObservation>,
    pub volume: Option<VolumeStatus>,
    pub fixture_manifest_digest: Option<String>,
    pub fixture_materialization_digest: Option<String>,
    pub failed: bool,
    pub execution_available: bool,
}

/// Sealed production adapter owner. No backend extraction, retry constructor,
/// arbitrary launch, cleanup, detach or renderer command is exposed. Separate
/// explicit trusted requests can drive only the fixed canary stages.
pub struct NativeExperimentWorkspaceOwner<'a> {
    // Drop the native client first, while mount, app lock and fixture handles
    // remain retained for its existing bounded cleanup attempt.
    metadata: Option<metadata::MetadataState>,
    restricted_canary: Option<restricted_canary::RestrictedCanaryState>,
    positive_control: Option<positive_control::PositiveControlState>,
    inner: ExperimentWorkspaceOwner<'a, NativeBackend<SystemPlatform>>,
    configuration: Option<configuration::ConfigurationState>,
    execution_intent: Option<execution_intent::ExecutionIntentState>,
}
impl Drop for NativeExperimentWorkspaceOwner<'_> {
    fn drop(&mut self) {
        self.inner.request_stop();
    }
}
impl<'a> ExperimentWorkspaceService<'a> {
    pub fn begin_native(
        &self,
        session: &CoreSession,
        permit: ExperimentReservationPermit<'a>,
        resources: NativeExperimentResources,
    ) -> NativeExperimentWorkspaceOwner<'a> {
        let expected = identity(permit.workspace_reservation());
        NativeExperimentWorkspaceOwner {
            metadata: None,
            configuration: None,
            execution_intent: None,
            positive_control: None,
            restricted_canary: None,
            inner: self.begin(
                session,
                permit,
                NativeBackend::new(expected, resources, SystemPlatform),
            ),
        }
    }
}
impl NativeExperimentWorkspaceOwner<'_> {
    pub fn record(&self) -> Option<&ExperimentWorkspaceHistory> {
        self.inner.record()
    }
    pub fn persistence_pending(&self) -> bool {
        self.inner.persistence_pending()
    }
    pub fn stop_token(&self) -> VolumeCancellation {
        self.inner.stop_token()
    }
    pub fn request_stop(&self) {
        self.inner.request_stop()
    }
    pub fn advance(&mut self) -> Result<&ExperimentWorkspaceHistory> {
        self.inner.advance()
    }
    /// Advance one separate fixed configuration transition on this original owner.
    /// Saved records cannot call this method or reconstruct its retained resources.
    pub fn advance_configuration(&mut self) -> Result<&ExperimentConfigurationHistory> {
        if self.metadata.is_some() {
            return Err(Error::Permission(
                "Separate metadata experiment already owns this fixture".into(),
            ));
        }
        if self.configuration.is_none() {
            match configuration::ConfigurationState::new(&self.inner) {
                Ok(state) => self.configuration = Some(state),
                Err(error) => {
                    if !matches!(error, Error::Persistence(_)) {
                        self.inner.stop.cancel();
                    }
                    return Err(error);
                }
            }
        }
        self.configuration
            .as_mut()
            .expect("configuration owner initialized")
            .advance(&mut self.inner)
    }
    pub fn configuration_record(&self) -> Option<&ExperimentConfigurationHistory> {
        self.configuration
            .as_ref()
            .and_then(configuration::ConfigurationState::record)
    }
    pub fn configuration_persistence_pending(&self) -> bool {
        self.configuration
            .as_ref()
            .is_some_and(configuration::ConfigurationState::persistence_pending)
    }
    /// Prepare fixed requested inputs only. An explicit request is not a User
    /// actor token, approval proof or permission to launch. No provider or
    /// canary process is started and no runtime input can be sent by this API.
    pub fn prepare_execution_intent(
        &mut self,
        request: &ExperimentExecutionIntentRequest,
    ) -> Result<&ExperimentExecutionIntentHistory> {
        if self.metadata.is_some() {
            return Err(Error::Permission(
                "Separate metadata experiment already owns this fixture".into(),
            ));
        }
        let configuration = self.configuration.as_ref().ok_or_else(|| {
            Error::Permission("Original staged configuration is unavailable".into())
        })?;
        if self.execution_intent.is_none() {
            self.execution_intent = Some(execution_intent::ExecutionIntentState::new(request)?);
        }
        self.execution_intent
            .as_mut()
            .expect("intent state initialized")
            .advance(&mut self.inner, configuration, request)
    }
    pub fn execution_intent_record(&self) -> Option<&ExperimentExecutionIntentHistory> {
        self.execution_intent
            .as_ref()
            .and_then(execution_intent::ExecutionIntentState::record)
    }
    pub fn execution_intent_persistence_pending(&self) -> bool {
        self.execution_intent
            .as_ref()
            .is_some_and(execution_intent::ExecutionIntentState::persistence_pending)
    }
    /// Explicit trusted Rust request for one fixed positive-control sidecar.
    /// Commits a claim only; no process is spawned by this method. Saved data
    /// cannot create the original owner or authorize a retry/new launch.
    pub fn request_positive_control(
        &mut self,
        request: &ExperimentPositiveControlRequest,
    ) -> Result<&ExperimentPositiveControlHistory> {
        if self.metadata.is_some() {
            return Err(Error::Permission(
                "Separate metadata experiment already owns this fixture".into(),
            ));
        }
        let config = self.configuration.as_ref().ok_or_else(|| {
            Error::Permission("Original staged configuration is unavailable".into())
        })?;
        let intent = self
            .execution_intent
            .as_ref()
            .ok_or_else(|| Error::Permission("Original execution intent is unavailable".into()))?;
        if self.positive_control.is_none() {
            self.positive_control = Some(positive_control::PositiveControlState::new(
                request,
                &self.inner.stop,
            )?);
        }
        self.positive_control
            .as_mut()
            .expect("control state initialized")
            .request(&self.inner, config, intent, request)
    }
    /// One fixed launch attempt or one bounded poll/final receipt. The caller
    /// retains this owner and must service it within the runner heartbeat bound.
    /// There is no provider launch, input write or automatic restricted stage.
    pub fn advance_positive_control(
        &mut self,
    ) -> Result<Option<&ExperimentPositiveControlHistory>> {
        if self.metadata.is_some() {
            return Err(Error::Permission(
                "Separate metadata experiment already owns this fixture".into(),
            ));
        }
        let config = self.configuration.as_ref().ok_or_else(|| {
            Error::Permission("Original staged configuration is unavailable".into())
        })?;
        let intent = self
            .execution_intent
            .as_ref()
            .ok_or_else(|| Error::Permission("Original execution intent is unavailable".into()))?;
        self.positive_control
            .as_mut()
            .ok_or_else(|| {
                Error::Permission("Explicit positive-control request is unavailable".into())
            })?
            .advance(&self.inner, config, intent)
    }
    pub fn positive_control_record(&self) -> Option<&ExperimentPositiveControlHistory> {
        self.positive_control
            .as_ref()
            .and_then(positive_control::PositiveControlState::record)
    }
    pub fn positive_control_persistence_pending(&self) -> bool {
        self.positive_control
            .as_ref()
            .is_some_and(positive_control::PositiveControlState::persistence_pending)
    }
    /// Commit one whole-sequence restricted canary claim on this original owner.
    /// Requires its original, completed positive control and a separate explicit
    /// trusted Rust request. This method launches no process and writes no input.
    pub fn request_restricted_canary(
        &mut self,
        request: &ExperimentRestrictedCanaryRequest,
    ) -> Result<&ExperimentRestrictedCanaryHistory> {
        if self.metadata.is_some() {
            return Err(Error::Permission(
                "Separate metadata experiment already owns this fixture".into(),
            ));
        }
        let config = self.configuration.as_ref().ok_or_else(|| {
            Error::Permission("Original staged configuration is unavailable".into())
        })?;
        let intent = self
            .execution_intent
            .as_ref()
            .ok_or_else(|| Error::Permission("Original execution intent is unavailable".into()))?;
        let positive = self
            .positive_control
            .as_ref()
            .ok_or_else(|| Error::Permission("Original positive control is unavailable".into()))?;
        if self.restricted_canary.is_none() {
            self.restricted_canary = Some(restricted_canary::RestrictedCanaryState::new(
                request,
                &self.inner.stop,
            )?);
        }
        self.restricted_canary
            .as_mut()
            .expect("restricted state initialized")
            .request(&self.inner, config, intent, positive, request)
    }
    /// One bounded poll or one latched fixed effect. The caller must retain and
    /// service the original owner within the runner heartbeat bound. History
    /// cannot reconstruct this state or resend an ambiguous operation.
    pub fn advance_restricted_canary(
        &mut self,
    ) -> Result<Option<&ExperimentRestrictedCanaryHistory>> {
        if self.metadata.is_some() {
            return Err(Error::Permission(
                "Separate metadata experiment already owns this fixture".into(),
            ));
        }
        let config = self.configuration.as_ref().ok_or_else(|| {
            Error::Permission("Original staged configuration is unavailable".into())
        })?;
        let intent = self
            .execution_intent
            .as_ref()
            .ok_or_else(|| Error::Permission("Original execution intent is unavailable".into()))?;
        let positive = self
            .positive_control
            .as_ref()
            .ok_or_else(|| Error::Permission("Original positive control is unavailable".into()))?;
        self.restricted_canary
            .as_mut()
            .ok_or_else(|| Error::Permission("Explicit restricted request is unavailable".into()))?
            .advance(&self.inner, config, intent, positive)
    }
    pub fn restricted_canary_record(&self) -> Option<&ExperimentRestrictedCanaryHistory> {
        self.restricted_canary
            .as_ref()
            .and_then(restricted_canary::RestrictedCanaryState::record)
    }
    pub fn restricted_canary_persistence_pending(&self) -> bool {
        self.restricted_canary
            .as_ref()
            .is_some_and(restricted_canary::RestrictedCanaryState::persistence_pending)
    }
    /// A separate explicit, trusted fixed experiment. This only commits a
    /// staging intent; it does not launch a provider, grant inference, or reuse
    /// an earlier V2 sidecar execution. Caller must keep the original owner.
    pub fn request_metadata_startup(
        &mut self,
        request: &ExperimentMetadataRequest,
    ) -> Result<&ExperimentMetadataHistory> {
        if self.execution_intent.is_some()
            || self.positive_control.is_some()
            || self.restricted_canary.is_some()
        {
            return Err(Error::Permission(
                "Another experiment already owns this fixture".into(),
            ));
        }
        let config = self.configuration.as_ref().ok_or_else(|| {
            Error::Permission("Original staged configuration is unavailable".into())
        })?;
        if self.metadata.is_none() {
            self.metadata = Some(metadata::MetadataState::new(&self.inner, config, request)?);
        }
        self.metadata
            .as_mut()
            .expect("metadata owner initialized")
            .request(&self.inner, config, request)
    }
    /// One bounded native staging, launch, poll, or fixed metadata write. Every
    /// stage is consumed once in memory before effects; history cannot resume it.
    pub fn advance_metadata_startup(&mut self) -> Result<Option<&ExperimentMetadataHistory>> {
        let config = self.configuration.as_ref().ok_or_else(|| {
            Error::Permission("Original staged configuration is unavailable".into())
        })?;
        self.metadata
            .as_mut()
            .ok_or_else(|| Error::Permission("Explicit metadata experiment is unavailable".into()))?
            .advance(&self.inner, config)
    }
    pub fn metadata_record(&self) -> Option<&ExperimentMetadataHistory> {
        self.metadata
            .as_ref()
            .and_then(metadata::MetadataState::record)
    }
    pub fn metadata_persistence_pending(&self) -> bool {
        self.metadata
            .as_ref()
            .is_some_and(metadata::MetadataState::persistence_pending)
    }
    pub fn facts(&self) -> NativeExperimentFacts {
        self.inner.backend.facts()
    }
}

struct Budget {
    deadline: Instant,
    wake: Option<mpsc::SyncSender<()>>,
    _worker: Option<thread::JoinHandle<()>>,
}
impl Budget {
    fn new(stop: &VolumeCancellation) -> std::result::Result<Self, ExperimentEffectFailure> {
        Self::for_duration(stop, TOTAL_BUDGET)
    }
    fn for_duration(
        stop: &VolumeCancellation,
        duration: Duration,
    ) -> std::result::Result<Self, ExperimentEffectFailure> {
        let deadline = Instant::now() + duration;
        let (wake, wait) = mpsc::sync_channel(1);
        let original_stop = stop.clone();
        let worker = thread::Builder::new()
            .name("experiment-preparation-deadline".into())
            .spawn(move || {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if matches!(
                    wait.recv_timeout(remaining),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    original_stop.cancel();
                }
            })
            .map_err(|_| ExperimentEffectFailure)?;
        Ok(Self {
            deadline,
            wake: Some(wake),
            _worker: Some(worker),
        })
    }
    fn finish(&mut self) {
        if let Some(wake) = self.wake.take() {
            let _ = wake.try_send(());
        }
        self._worker.take();
    }
    fn remaining(
        &self,
        stop: &VolumeCancellation,
    ) -> std::result::Result<Duration, ExperimentEffectFailure> {
        if stop.is_cancelled() {
            return Err(ExperimentEffectFailure);
        }
        let remaining = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero());
        if remaining.is_none() {
            stop.cancel();
        }
        remaining.ok_or(ExperimentEffectFailure)
    }
    fn options(
        &self,
        stop: &VolumeCancellation,
    ) -> std::result::Result<VolumeOperationOptions, ExperimentEffectFailure> {
        Ok(VolumeOperationOptions {
            timeout: self.remaining(stop)?,
            max_output_bytes: 1024 * 1024,
            cancellation: stop.clone(),
        })
    }
}
impl Drop for Budget {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Private boundary: injected implementations exist only in unit tests. Public
/// callers cannot construct or call the production backend through the trait.
trait Platform {
    type Enrollment;
    type Key;
    type Volume;
    type Mount;
    type FailedVolume;
    fn begin_key(
        &mut self,
        binding: ExperimentKeyBinding,
        budget: Duration,
        keepalive: Arc<ApplicationKeepalive>,
    ) -> std::result::Result<Self::Enrollment, ExperimentEffectFailure>;
    fn poll_key(&self, owner: &Self::Enrollment) -> ExperimentKeyStatus;
    fn abandon_key(&self, owner: &Self::Enrollment);
    fn take_key(&self, owner: &mut Self::Enrollment) -> Option<Self::Key>;
    fn create(
        &mut self,
        root: &ExperimentVolumeRoot,
        id: Uuid,
        size: u64,
        key: &Self::Key,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<Self::Volume, Self::FailedVolume>;
    fn volume_status(&self, volume: &Self::Volume) -> VolumeStatus;
    fn attach(
        &mut self,
        volume: Self::Volume,
        key: &Self::Key,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<Self::Mount, Self::FailedVolume>;
    fn verify_mount(
        &self,
        mount: &Self::Mount,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<(), ExperimentEffectFailure>;
    fn mount_status(&self, mount: &Self::Mount) -> VolumeStatus;
    fn mount_path<'m>(&self, mount: &'m Self::Mount) -> &'m Path;
}
struct SystemPlatform;
impl Platform for SystemPlatform {
    type Enrollment = ExperimentKeyEnrollment;
    type Key = FreshExperimentKey;
    type Volume = WorkspaceVolume;
    type Mount = MountedVolume;
    type FailedVolume = RetainedVolumeFailure;
    fn begin_key(
        &mut self,
        binding: ExperimentKeyBinding,
        budget: Duration,
        keepalive: Arc<ApplicationKeepalive>,
    ) -> std::result::Result<Self::Enrollment, ExperimentEffectFailure> {
        ExperimentKeyEnrollment::begin_fresh(binding, budget, keepalive)
            .map_err(|_| ExperimentEffectFailure)
    }
    fn poll_key(&self, o: &Self::Enrollment) -> ExperimentKeyStatus {
        o.poll()
    }
    fn abandon_key(&self, o: &Self::Enrollment) {
        o.abandon(ExperimentKeyAbandonment::Stopped)
    }
    fn take_key(&self, o: &mut Self::Enrollment) -> Option<Self::Key> {
        o.take_key_once()
    }
    fn create(
        &mut self,
        root: &ExperimentVolumeRoot,
        id: Uuid,
        size: u64,
        key: &Self::Key,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<Self::Volume, Self::FailedVolume> {
        key.with_bytes(|bytes| root.create_volume_retained(id, size, bytes, options))
    }
    fn volume_status(&self, v: &Self::Volume) -> VolumeStatus {
        v.durable_status()
    }
    fn attach(
        &mut self,
        v: Self::Volume,
        key: &Self::Key,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<Self::Mount, Self::FailedVolume> {
        key.with_bytes(|bytes| v.attach_retained_with_options(bytes, options))
    }
    fn verify_mount(
        &self,
        m: &Self::Mount,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<(), ExperimentEffectFailure> {
        m.verify_with_options(options)
            .map_err(|_| ExperimentEffectFailure)
    }
    fn mount_status(&self, m: &Self::Mount) -> VolumeStatus {
        m.durable_status()
    }
    fn mount_path<'m>(&self, m: &'m Self::Mount) -> &'m Path {
        m.mount_path()
    }
}

struct NativeBackend<P: Platform> {
    expected: ExperimentEffectIdentity,
    resources: NativeExperimentResources,
    platform: P,
    facts: NativeExperimentFacts,
    budget: Option<Budget>,
    application_directory: Option<File>,
    root: Option<ExperimentVolumeRoot>,
    root_failure: Option<ExperimentVolumeRootFailure>,
    enrollment: Option<P::Enrollment>,
    key: Option<P::Key>,
    volume: Option<P::Volume>,
    mount: Option<P::Mount>,
    volume_failure: Option<P::FailedVolume>,
    mount_directory: Option<File>,
    parent: Option<HeldQualificationParent>,
    child: Option<HeldQualificationDirectory>,
    fixture: Option<MaterializedQualificationFixture>,
    allocate_called: bool,
    prepare_called: bool,
}
struct AllocationSeal {
    identity: ExperimentEffectIdentity,
}
struct PreparationSeal;
impl<P: Platform> NativeBackend<P> {
    fn new(
        expected: ExperimentEffectIdentity,
        resources: NativeExperimentResources,
        platform: P,
    ) -> Self {
        Self {
            facts: NativeExperimentFacts {
                identity: expected.clone(),
                host_available_bytes: None,
                key: None,
                root: None,
                volume: None,
                fixture_manifest_digest: None,
                fixture_materialization_digest: None,
                failed: false,
                execution_available: false,
            },
            expected,
            resources,
            platform,
            budget: None,
            application_directory: None,
            root: None,
            root_failure: None,
            enrollment: None,
            key: None,
            volume: None,
            mount: None,
            volume_failure: None,
            mount_directory: None,
            parent: None,
            child: None,
            fixture: None,
            allocate_called: false,
            prepare_called: false,
        }
    }
    fn facts(&self) -> NativeExperimentFacts {
        let mut facts = self.facts.clone();
        if let Some(enrollment) = &self.enrollment {
            facts.key = Some(self.platform.poll_key(enrollment));
        }
        facts
    }
    fn check(
        &self,
        identity: &ExperimentEffectIdentity,
        stop: &VolumeCancellation,
    ) -> std::result::Result<(), ExperimentEffectFailure> {
        if identity != &self.expected
            || identity.reserved_disk_mib != RESERVED_DISK_MIB
            || identity.fixture_manifest_digest
                != BoundaryCanariesV1::fixed().manifest().manifest_digest
        {
            return Err(ExperimentEffectFailure);
        }
        self.budget
            .as_ref()
            .ok_or(ExperimentEffectFailure)?
            .remaining(stop)?;
        self.verify_application()?;
        if let Some(root) = &self.root {
            root.verify(stop).map_err(|_| ExperimentEffectFailure)?;
        }
        Ok(())
    }
    fn verify_application(&self) -> std::result::Result<(), ExperimentEffectFailure> {
        let directory = self
            .application_directory
            .as_ref()
            .ok_or(ExperimentEffectFailure)?;
        verify_directory(&self.resources.directory, directory)?;
        match &*self.resources.application_lock {
            ApplicationKeepalive::Retained { base, selected } => {
                base.verify_root(base.root_path())
                    .map_err(|_| ExperimentEffectFailure)?;
                selected
                    .as_ref()
                    .unwrap_or(base)
                    .verify_root(&self.resources.directory)
                    .map_err(|_| ExperimentEffectFailure)?;
            }
            ApplicationKeepalive::Legacy(file) => {
                let path = self.resources.directory.join("application.lock");
                let original = file.metadata().map_err(|_| ExperimentEffectFailure)?;
                let current = fs::symlink_metadata(path).map_err(|_| ExperimentEffectFailure)?;
                if !current.is_file()
                    || current.file_type().is_symlink()
                    || current.nlink() != 1
                    || original.nlink() != 1
                    || current.uid() != unsafe { libc::geteuid() }
                    || current.mode() & 0o022 != 0
                    || (current.dev(), current.ino()) != (original.dev(), original.ino())
                    || current.dev()
                        != directory
                            .metadata()
                            .map_err(|_| ExperimentEffectFailure)?
                            .dev()
                {
                    return Err(ExperimentEffectFailure);
                }
            }
        }
        Ok(())
    }
    fn allocate_inner(
        &mut self,
        identity: &ExperimentEffectIdentity,
        stop: &VolumeCancellation,
    ) -> std::result::Result<ExperimentBackendObservation, ExperimentEffectFailure> {
        self.budget = Some(Budget::new(stop)?);
        // The exact supplied app-lock file already lives in resources, including
        // when opening/validating its original application directory fails.
        self.application_directory = Some(open_directory_descriptor(&self.resources.directory)?);
        self.check(identity, stop)?;
        self.facts.host_available_bytes =
            available_bytes(self.application_directory.as_ref().unwrap());
        if self
            .facts
            .host_available_bytes
            .is_some_and(|n| n < RESERVED_DISK_MIB * 1024 * 1024)
        {
            return Err(ExperimentEffectFailure);
        }
        match ExperimentVolumeRoot::create_from_held_parent(
            &self.resources.directory,
            self.application_directory.as_ref().unwrap(),
            stop,
        ) {
            Ok(root) => self.root = Some(root),
            Err(failure) => {
                self.root_failure = Some(failure);
                return Err(ExperimentEffectFailure);
            }
        }
        self.facts.root = Some(
            self.root
                .as_ref()
                .unwrap()
                .verify(stop)
                .map_err(|_| ExperimentEffectFailure)?,
        );
        self.check(identity, stop)?;
        let binding = ExperimentKeyBinding::new(
            identity.experiment_id,
            identity.volume_id,
            &identity.reservation_digest,
        )
        .map_err(|_| ExperimentEffectFailure)?;
        self.enrollment = Some(
            self.platform.begin_key(
                binding,
                self.budget
                    .as_ref()
                    .unwrap()
                    .remaining(stop)?
                    .min(KEY_BUDGET),
                self.resources.application_lock.clone(),
            )?,
        );
        loop {
            if self.check(identity, stop).is_err() {
                self.platform.abandon_key(self.enrollment.as_ref().unwrap());
                return Err(ExperimentEffectFailure);
            }
            let status = self.platform.poll_key(self.enrollment.as_ref().unwrap());
            self.facts.key = Some(status.clone());
            if status.abandonment.is_some()
                || status.binding.experiment_id() != identity.experiment_id
                || status.binding.volume_id() != identity.volume_id
                || status.binding.reservation_digest() != identity.reservation_digest
                || status.key_taken
            {
                return Err(ExperimentEffectFailure);
            }
            if let Some(outcome) = status.completion {
                if outcome != ExperimentKeyCompletion::Added || !status.native_call_started {
                    return Err(ExperimentEffectFailure);
                }
                self.key = Some(
                    self.platform
                        .take_key(self.enrollment.as_mut().unwrap())
                        .ok_or(ExperimentEffectFailure)?,
                );
                break;
            }
            if status.worker_finished {
                return Err(ExperimentEffectFailure);
            }
            thread::sleep(KEY_POLL.min(self.budget.as_ref().unwrap().remaining(stop)?));
        }
        self.check(identity, stop)?;
        let options = self.budget.as_ref().unwrap().options(stop)?;
        match self.platform.create(
            self.root.as_ref().unwrap(),
            identity.volume_id,
            RESERVED_DISK_MIB,
            self.key.as_ref().unwrap(),
            &options,
        ) {
            Ok(volume) => self.volume = Some(volume),
            Err(failure) => {
                self.volume_failure = Some(failure);
                return Err(ExperimentEffectFailure);
            }
        }
        let status = self.platform.volume_status(self.volume.as_ref().unwrap());
        self.facts.volume = Some(status.clone());
        if status.id != identity.volume_id
            || status.state != VolumeLifecycleState::Detached
            || status.pending_operation.is_some()
        {
            return Err(ExperimentEffectFailure);
        }
        self.check(identity, stop)?;
        Ok(ExperimentBackendObservation {
            digest: hash(&(
                "nativeExperimentAllocationV1",
                identity,
                &self.facts.root,
                &status,
                self.facts.host_available_bytes,
            ))?,
            fixture_manifest_digest: None,
        })
    }
    fn prepare_inner(
        &mut self,
        identity: &ExperimentEffectIdentity,
        stop: &VolumeCancellation,
    ) -> std::result::Result<ExperimentBackendObservation, ExperimentEffectFailure> {
        self.check(identity, stop)?;
        let options = self.budget.as_ref().unwrap().options(stop)?;
        let key = self.key.as_ref().ok_or(ExperimentEffectFailure)?;
        let volume = self.volume.take().ok_or(ExperimentEffectFailure)?;
        match self.platform.attach(volume, key, &options) {
            Ok(mount) => self.mount = Some(mount),
            Err(failure) => {
                self.volume_failure = Some(failure);
                return Err(ExperimentEffectFailure);
            }
        }
        self.check(identity, stop)?;
        self.platform.verify_mount(
            self.mount.as_ref().unwrap(),
            &self.budget.as_ref().unwrap().options(stop)?,
        )?;
        let status = self.platform.mount_status(self.mount.as_ref().unwrap());
        self.facts.volume = Some(status.clone());
        let mount_path = self
            .platform
            .mount_path(self.mount.as_ref().unwrap())
            .to_owned();
        if status.id != identity.volume_id
            || status.state != VolumeLifecycleState::Mounted
            || status.pending_operation.is_some()
            || status
                .volume_uuid
                .as_ref()
                .and_then(|id| Uuid::parse_str(id).ok())
                .is_none()
        {
            return Err(ExperimentEffectFailure);
        }
        self.mount_directory = Some(open_directory_descriptor(&mount_path)?);
        verify_directory(&mount_path, self.mount_directory.as_ref().unwrap())?;
        self.parent = Some(
            HeldQualificationParent::from_held_directory(
                &mount_path,
                self.mount_directory.as_ref().unwrap(),
            )
            .map_err(|_| ExperimentEffectFailure)?,
        );
        self.platform.verify_mount(
            self.mount.as_ref().unwrap(),
            &self.budget.as_ref().unwrap().options(stop)?,
        )?;
        self.check(identity, stop)?;
        self.child = Some(
            self.parent
                .as_ref()
                .unwrap()
                .create_private_child(stop)
                .map_err(|_| ExperimentEffectFailure)?,
        );
        self.check(identity, stop)?;
        self.fixture = Some(
            BoundaryCanariesV1::fixed()
                .materialize_with_cancellation(self.child.as_ref().unwrap(), stop)
                .map_err(|_| ExperimentEffectFailure)?,
        );
        let fixture = self.fixture.as_ref().unwrap();
        self.facts.fixture_manifest_digest = Some(fixture.record().fixture.manifest_digest.clone());
        self.facts.fixture_materialization_digest =
            Some(fixture.record().materialization_digest.clone());
        fixture
            .verify_pristine_with_cancellation(stop)
            .map_err(|_| ExperimentEffectFailure)?;
        self.platform.verify_mount(
            self.mount.as_ref().unwrap(),
            &self.budget.as_ref().unwrap().options(stop)?,
        )?;
        self.check(identity, stop)?;
        Ok(ExperimentBackendObservation {
            digest: hash(&(
                "nativeExperimentPreparationV1",
                identity,
                &self.facts.root,
                &status,
                &fixture.record().root_identity,
                &fixture.record().repository_identity,
                &fixture.record().git_identity,
                &fixture.record().materialization_digest,
            ))?,
            fixture_manifest_digest: Some(identity.fixture_manifest_digest.clone()),
        })
    }
}
impl<P: Platform> ExperimentWorkspaceBackend for NativeBackend<P> {
    type Allocation = AllocationSeal;
    type Preparation = PreparationSeal;
    fn allocate(
        &mut self,
        identity: &ExperimentEffectIdentity,
        stop: &VolumeCancellation,
    ) -> std::result::Result<(AllocationSeal, ExperimentBackendObservation), ExperimentEffectFailure>
    {
        if self.allocate_called {
            self.disarm_failed(stop);
            return Err(ExperimentEffectFailure);
        }
        self.allocate_called = true;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.allocate_inner(identity, stop)
        }))
        .unwrap_or(Err(ExperimentEffectFailure));
        match outcome {
            Ok(observation) => Ok((
                AllocationSeal {
                    identity: identity.clone(),
                },
                observation,
            )),
            Err(e) => {
                self.disarm_failed(stop);
                Err(e)
            }
        }
    }
    fn prepare(
        &mut self,
        identity: &ExperimentEffectIdentity,
        allocation: &mut AllocationSeal,
        stop: &VolumeCancellation,
    ) -> std::result::Result<(PreparationSeal, ExperimentBackendObservation), ExperimentEffectFailure>
    {
        if self.prepare_called || &allocation.identity != identity {
            self.disarm_failed(stop);
            return Err(ExperimentEffectFailure);
        }
        self.prepare_called = true;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.prepare_inner(identity, stop)
        }))
        .unwrap_or(Err(ExperimentEffectFailure));
        match outcome {
            Ok(observation) => {
                self.budget.as_mut().unwrap().finish();
                Ok((PreparationSeal, observation))
            }
            Err(e) => {
                self.disarm_failed(stop);
                Err(e)
            }
        }
    }
}
impl<P: Platform> NativeBackend<P> {
    fn disarm_failed(&mut self, stop: &VolumeCancellation) {
        self.facts.failed = true;
        stop.cancel();
        if let Some(enrollment) = &self.enrollment {
            self.platform.abandon_key(enrollment);
        }
    }
}
impl<P: Platform> Drop for NativeBackend<P> {
    fn drop(&mut self) {
        if let Some(enrollment) = &self.enrollment {
            self.platform.abandon_key(enrollment);
        }
    }
}
fn open_directory_descriptor(path: &Path) -> std::result::Result<File, ExperimentEffectFailure> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| ExperimentEffectFailure)?;
    Ok(file)
}
fn verify_directory(path: &Path, file: &File) -> std::result::Result<(), ExperimentEffectFailure> {
    let current = fs::symlink_metadata(path).map_err(|_| ExperimentEffectFailure)?;
    let held = file.metadata().map_err(|_| ExperimentEffectFailure)?;
    if !path.is_absolute()
        || path.as_os_str().len() > 4096
        || path.canonicalize().map_err(|_| ExperimentEffectFailure)? != path
        || !current.is_dir()
        || current.file_type().is_symlink()
        || current.uid() != unsafe { libc::geteuid() }
        || current.mode() & 0o7777 != 0o700
        || (current.dev(), current.ino()) != (held.dev(), held.ino())
    {
        return Err(ExperimentEffectFailure);
    }
    Ok(())
}
fn available_bytes(directory: &File) -> Option<u64> {
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::fstatvfs(directory.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return None;
    }
    let stat = unsafe { stat.assume_init() };
    u64::from(stat.f_bavail).checked_mul(stat.f_frsize)
}
fn hash(value: &impl Serialize) -> std::result::Result<String, ExperimentEffectFailure> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|_| ExperimentEffectFailure)?)
    ))
}

#[cfg(test)]
#[path = "experiment_workspace_native_tests.rs"]
mod tests;
