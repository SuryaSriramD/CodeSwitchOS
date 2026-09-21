//! Original-owner retention through create/attach failures. No adoption or retry.
use super::*;
use std::{
    ffi::CString,
    os::fd::{AsRawFd, FromRawFd},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeFailureStage {
    Preflight,
    ContainerCreate,
    ContainerOpen,
    ContainerPermissions,
    LeaseOpen,
    LeaseAcquire,
    InitialManifest,
    CreateImage,
    CreatedImageMetadata,
    VerifyCreatedImage,
    SettleCreated,
    AttachPreflight,
    ExistingMountPublication,
    MountpointPreparation,
    AttachIntent,
    AttachImage,
    VerifyAttachedImage,
    MountedMetadata,
    SettleMounted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeRetention {
    pub parent_held: bool,
    pub container_held: bool,
    pub lease_file_held: bool,
    pub exclusive_lease_held: bool,
    /// Set before a local mutation call, including a syscall returning error.
    pub mutation_may_have_started: bool,
    /// Set before invoking create/attach, never inferred from successful exit.
    pub native_mutation_may_have_started: bool,
}

/// Opaque quarantine owner. No Clone/Deserialize, owner conversion, retry,
/// mount, execution or detach method. Drop closes descriptors; no cleanup.
pub struct RetainedVolumeFailure {
    error: Error,
    publication_error: Option<Error>,
    stage: VolumeFailureStage,
    retained: Box<PartialVolume>,
}
impl std::fmt::Debug for RetainedVolumeFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetainedVolumeFailure")
            .field("error", &self.error)
            .field("stage", &self.stage)
            .field("retention", &self.retention())
            .finish_non_exhaustive()
    }
}
impl RetainedVolumeFailure {
    pub fn error(&self) -> &Error {
        &self.error
    }
    pub fn publication_error(&self) -> Option<&Error> {
        self.publication_error.as_ref()
    }
    pub fn stage(&self) -> VolumeFailureStage {
        self.stage
    }
    pub fn retention(&self) -> VolumeRetention {
        VolumeRetention {
            parent_held: self.retained.root.is_some() || self.retained.volume.is_some(),
            container_held: self.retained.container.is_some() || self.retained.volume.is_some(),
            lease_file_held: self.retained.lease.is_some() || self.retained.volume.is_some(),
            exclusive_lease_held: self.retained.lease_locked || self.retained.volume.is_some(),
            mutation_may_have_started: self.retained.mutation,
            native_mutation_may_have_started: self.retained.native_mutation,
        }
    }
    /// Retained in-memory metadata only; failed persistence may differ on disk.
    pub fn attempted_status(&self) -> Option<VolumeStatus> {
        self.retained
            .volume
            .as_ref()
            .map(WorkspaceVolume::durable_status)
    }
    // Preserve error precedence of old wrappers, including mark_uncertain failure.
    pub(super) fn into_legacy_error(self) -> Error {
        self.publication_error.unwrap_or(self.error)
    }
}
#[derive(Default)]
struct PartialVolume {
    root: Option<Root>,
    container: Option<Root>,
    lease: Option<File>,
    lease_locked: bool,
    volume: Option<WorkspaceVolume>,
    mutation: bool,
    native_mutation: bool,
}
impl PartialVolume {
    fn fail(
        self,
        error: Error,
        publication_error: Option<Error>,
        stage: VolumeFailureStage,
    ) -> RetainedVolumeFailure {
        RetainedVolumeFailure {
            error,
            publication_error,
            stage,
            retained: Box::new(self),
        }
    }
}

impl WorkspaceVolume {
    /// Retains every acquired descriptor if creation is rejected or incomplete.
    /// No original owner is reconstructed from a path or persisted status.
    pub fn create_retained_with_options(
        app_root: &Path,
        id: Uuid,
        size_mib: u64,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> std::result::Result<Self, RetainedVolumeFailure> {
        Self::create_retained_with_root(|| owned_root(app_root), id, size_mib, key, options)
    }

    pub(super) fn create_retained_with_root(
        original_root: impl FnOnce() -> Result<(Root, RootMarker)>,
        id: Uuid,
        size_mib: u64,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> std::result::Result<Self, RetainedVolumeFailure> {
        let mut held = PartialVolume::default();
        let mut stage = VolumeFailureStage::Preflight;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
            let context = Context::new(options)?;
            if !(128..=1_048_576).contains(&size_mib) {
                return Err(Error::Unsupported(
                    "volume size must be 128 MiB..1 TiB".into(),
                ));
            }
            let (root, marker) = original_root()?;
            held.root = Some(root);
            let name = CString::new(id.to_string()).map_err(|_| Error::VolumeIdentity)?;
            held.root.as_ref().unwrap().verify()?;
            stage = VolumeFailureStage::ContainerCreate;
            held.mutation = true;
            boundary(stage)?;
            let parent = &held.root.as_ref().unwrap().directory;
            if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            stage = VolumeFailureStage::ContainerOpen;
            boundary(stage)?;
            let descriptor = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if descriptor < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            held.container = Some(Root {
                path: held.root.as_ref().unwrap().path.join(id.to_string()),
                directory: unsafe { File::from_raw_fd(descriptor) },
            });
            stage = VolumeFailureStage::ContainerPermissions;
            boundary(stage)?;
            let container = held.container.as_ref().unwrap();
            container
                .directory
                .set_permissions(fs::Permissions::from_mode(0o700))?;
            container.verify()?;
            private_directory(container)?;
            stage = VolumeFailureStage::LeaseOpen;
            boundary(stage)?;
            let lease_name = c"lifecycle.lock";
            let descriptor = unsafe {
                libc::openat(
                    container.directory.as_raw_fd(),
                    lease_name.as_ptr(),
                    libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    0o600 as libc::c_uint,
                )
            };
            if descriptor < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            held.lease = Some(unsafe { File::from_raw_fd(descriptor) });
            stage = VolumeFailureStage::LeaseAcquire;
            boundary(stage)?;
            let metadata = held.lease.as_ref().unwrap().metadata()?;
            if !metadata.is_file()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.mode() & 0o077 != 0
                || metadata.nlink() != 1
            {
                return Err(Error::VolumeIdentity);
            }
            held.lease.as_ref().unwrap().try_lock_exclusive()?;
            held.lease_locked = true;
            let manifest = Manifest {
                version: 2,
                id,
                root_id: marker.id,
                container_identity: safe_fs::identity(&container.directory.metadata()?),
                image_identity: None,
                volume_uuid: None,
                state: VolumeLifecycleState::Creating,
                pending: Some(PendingOperation {
                    id: Uuid::new_v4(),
                    operation: VolumeMutation::Create,
                }),
            };
            held.volume = Some(WorkspaceVolume {
                root: held.root.take().unwrap(),
                container: held.container.take().unwrap(),
                manifest,
                _lease: held.lease.take().unwrap(),
            });
            stage = VolumeFailureStage::InitialManifest;
            boundary(stage)?;
            let volume = held.volume.as_mut().unwrap();
            volume.root.verify()?;
            volume.container.verify()?;
            write_new_json(&volume.container.path.join(MANIFEST), &volume.manifest)?;
            volume.container.directory.sync_all()?;
            volume.root.directory.sync_all()?;
            stage = VolumeFailureStage::CreateImage;
            held.native_mutation = true;
            boundary(stage)?;
            let image = volume.image_path();
            let args: Vec<OsString> = vec![
                "create".into(),
                "-size".into(),
                format!("{size_mib}m").into(),
                "-type".into(),
                "SPARSE".into(),
                "-fs".into(),
                "APFS".into(),
                "-volname".into(),
                format!("CodeSwitchOS-{}", &id.to_string()[..8]).into(),
                "-encryption".into(),
                "AES-256".into(),
                "-stdinpass".into(),
                "-nospotlight".into(),
                image.as_os_str().into(),
            ];
            mutation_command(&args, key, &context, volume)?;
            stage = VolumeFailureStage::CreatedImageMetadata;
            boundary(stage)?;
            fs::set_permissions(&image, fs::Permissions::from_mode(0o600))?;
            volume.manifest.image_identity = Some(safe_fs::identity(
                &regular_private_file(&image)?.metadata()?,
            ));
            volume.persist_manifest()?;
            stage = VolumeFailureStage::VerifyCreatedImage;
            boundary(stage)?;
            encrypted(&image, &context)?;
            volume.root.verify()?;
            stage = VolumeFailureStage::SettleCreated;
            boundary(stage)?;
            volume.settle(VolumeLifecycleState::Detached)
        }))
        .unwrap_or_else(|_| Err(interrupted()));
        match result {
            Ok(()) => Ok(held.volume.take().unwrap()),
            Err(error) => {
                let publication_error = if held.native_mutation {
                    held.volume.as_mut().and_then(publication_failure)
                } else {
                    None
                };
                Err(held.fail(error, publication_error, stage))
            }
        }
    }

    /// Every failure privately retains the consumed original volume/lease,
    /// including option/preflight rejection before an attach was attempted.
    pub fn attach_retained_with_options(
        self,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> std::result::Result<MountedVolume, RetainedVolumeFailure> {
        let mut held = PartialVolume {
            volume: Some(self),
            ..Default::default()
        };
        let mut stage = VolumeFailureStage::AttachPreflight;
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<MountIdentity> {
                let context = Context::new(options)?;
                let volume = held.volume.as_mut().unwrap();
                if volume.manifest.pending.is_some() {
                    return Err(Error::ReconciliationRequired);
                }
                boundary(stage)?;
                preflight(volume, &context)?;
                if let Some(identity) = inspect(volume, &context)? {
                    stage = VolumeFailureStage::ExistingMountPublication;
                    held.mutation = true;
                    boundary(stage)?;
                    volume.record_mount_uuid(&identity.volume_uuid)?;
                    volume.settle(VolumeLifecycleState::Mounted)?;
                    return Ok(identity);
                }
                let mountpoint = volume.mount_path();
                match fs::symlink_metadata(&mountpoint) {
                    Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                        if fs::read_dir(&mountpoint)?.next().is_some()
                            || metadata.dev() != volume.container.directory.metadata()?.dev()
                        {
                            return Err(Error::VolumeIdentity);
                        }
                    }
                    Ok(_) => return Err(Error::VolumeIdentity),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        stage = VolumeFailureStage::MountpointPreparation;
                        held.mutation = true;
                        boundary(stage)?;
                        fs::create_dir(&mountpoint)?;
                    }
                    Err(error) => return Err(error.into()),
                }
                context.check()?;
                stage = VolumeFailureStage::AttachIntent;
                held.mutation = true;
                boundary(stage)?;
                volume.begin(VolumeMutation::Attach)?;
                stage = VolumeFailureStage::AttachImage;
                held.native_mutation = true;
                boundary(stage)?;
                let args: Vec<OsString> = vec![
                    "attach".into(),
                    volume.image_path().into_os_string(),
                    "-stdinpass".into(),
                    "-mountpoint".into(),
                    mountpoint.into_os_string(),
                    "-nobrowse".into(),
                    "-noautoopen".into(),
                    "-owners".into(),
                    "on".into(),
                    "-plist".into(),
                ];
                mutation_command(&args, key, &context, volume)?;
                stage = VolumeFailureStage::VerifyAttachedImage;
                boundary(stage)?;
                let identity = inspect(volume, &context)?.ok_or(Error::VolumeIdentity)?;
                stage = VolumeFailureStage::MountedMetadata;
                boundary(stage)?;
                volume.record_mount_uuid(&identity.volume_uuid)?;
                fs::set_permissions(&identity.mountpoint, fs::Permissions::from_mode(0o700))?;
                stage = VolumeFailureStage::SettleMounted;
                boundary(stage)?;
                volume.settle(VolumeLifecycleState::Mounted)?;
                Ok(identity)
            }))
            .unwrap_or_else(|_| Err(interrupted()));
        match result {
            Ok(identity) => Ok(MountedVolume {
                volume: held.volume.take().unwrap(),
                identity,
            }),
            Err(error) => {
                let publication_error = if held.native_mutation {
                    held.volume.as_mut().and_then(publication_failure)
                } else {
                    None
                };
                Err(held.fail(error, publication_error, stage))
            }
        }
    }
}

fn boundary(stage: VolumeFailureStage) -> Result<()> {
    #[cfg(test)]
    {
        tests::boundary(stage)?;
    }
    #[cfg(not(test))]
    let _ = stage;
    Ok(())
}
fn uncertain(volume: &mut WorkspaceVolume) -> Result<()> {
    #[cfg(test)]
    {
        tests::uncertain()?;
    }
    volume.mark_uncertain()
}
fn interrupted() -> Error {
    Error::Unsupported("volume operation interrupted while retaining original resources".into())
}
fn publication_failure(volume: &mut WorkspaceVolume) -> Option<Error> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| uncertain(volume)))
        .unwrap_or_else(|_| Err(interrupted()))
        .err()
}
fn mutation_command(
    args: &[OsString],
    key: &[u8; 32],
    context: &Context,
    volume: &WorkspaceVolume,
) -> Result<()> {
    #[cfg(test)]
    if let Some(result) = tests::mutation_command(volume) {
        return result;
    }
    #[cfg(not(test))]
    let _ = volume;
    command("/usr/bin/hdiutil", args, Some(key), context).map(|_| ())
}
fn encrypted(image: &Path, context: &Context) -> Result<()> {
    #[cfg(test)]
    if tests::synthetic() {
        return Ok(());
    }
    verify_encrypted(image, context)
}
fn preflight(volume: &WorkspaceVolume, context: &Context) -> Result<()> {
    #[cfg(test)]
    if tests::synthetic() {
        return volume.verify_image_identity();
    }
    volume.verify_image(context)
}
fn inspect(volume: &WorkspaceVolume, context: &Context) -> Result<Option<MountIdentity>> {
    #[cfg(test)]
    if let Some(result) = tests::inspect(volume) {
        return result;
    }
    volume.inspect_mount(context)
}
#[cfg(test)]
#[path = "volume_retained_tests.rs"]
mod tests;
