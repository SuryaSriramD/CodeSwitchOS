//! AES-256 encrypted disk images containing APFS, mounted only at app-owned stable paths.

use crate::{
    helper::{self, Context},
    safe_fs::{self, Root},
    Error, Result, VolumeOperationOptions,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const ROOT_MARKER: &str = ".codeswitch-workspace-root.json";
const IMAGE: &str = "workspace.sparseimage";
const MANIFEST: &str = "volume.json";

#[path = "volume_retained.rs"]
mod retained;
pub use retained::{RetainedVolumeFailure, VolumeFailureStage, VolumeRetention};
#[path = "volume_experiment_root.rs"]
mod experiment_root;
pub use experiment_root::{
    ExperimentRootObservation, ExperimentVolumeRoot, ExperimentVolumeRootFailure,
};

#[derive(Serialize, Deserialize)]
struct RootMarker {
    version: u32,
    id: Uuid,
}

#[derive(Clone, Serialize, Deserialize)]
struct Manifest {
    version: u32,
    id: Uuid,
    root_id: Uuid,
    container_identity: (u64, u64),
    #[serde(default)]
    image_identity: Option<(u64, u64)>,
    volume_uuid: Option<String>,
    #[serde(default)]
    state: VolumeLifecycleState,
    #[serde(default)]
    pending: Option<PendingOperation>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VolumeLifecycleState {
    #[default]
    Unverified,
    Creating,
    Detached,
    Attaching,
    Mounted,
    Detaching,
    ReconciliationRequired,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VolumeMutation {
    Create,
    Attach,
    Detach,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingOperation {
    id: Uuid,
    operation: VolumeMutation,
}

/// Durable app metadata, not a claim about the live device until identity checks finish.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeStatus {
    pub id: Uuid,
    pub state: VolumeLifecycleState,
    pub pending_operation: Option<VolumeMutation>,
    pub operation_id: Option<Uuid>,
    pub volume_uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeReconciliation {
    pub status: VolumeStatus,
    pub settled: bool,
}

/// Owns an exclusive lifecycle lease; key material is never retained in this handle.
pub struct WorkspaceVolume {
    root: Root,
    container: Root,
    manifest: Manifest,
    _lease: File,
}

/// A verified mounted image. Drop does not detach: shutdown must explicitly stop writers and detach.
pub struct MountedVolume {
    volume: WorkspaceVolume,
    identity: MountIdentity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MountIdentity {
    device: String,
    mountpoint: PathBuf,
    volume_uuid: String,
}

impl WorkspaceVolume {
    /// Validate an existing app-owned root without creating files or launching a helper.
    pub fn validate_root(path: &Path) -> Result<()> {
        owned_root(path).map(|_| ())
    }

    /// Creates a new private app-owned root. Never adopts an existing arbitrary directory.
    pub fn initialize_root(path: &Path) -> Result<()> {
        fs::create_dir(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        let root = Root::open(path)?;
        let marker = RootMarker {
            version: 1,
            id: Uuid::new_v4(),
        };
        write_new_json(&root.path.join(ROOT_MARKER), &marker)?;
        root.directory.sync_all()?;
        Ok(())
    }

    /// The key must be a dedicated random 32-byte workspace-volume key managed by the application.
    /// Its hex encoding is sent as a NUL-terminated stdin passphrase, never a CLI argument.
    pub fn create(app_root: &Path, id: Uuid, size_mib: u64, key: &[u8; 32]) -> Result<Self> {
        Self::create_with_options(
            app_root,
            id,
            size_mib,
            key,
            &VolumeOperationOptions::default(),
        )
    }

    pub fn create_with_options(
        app_root: &Path,
        id: Uuid,
        size_mib: u64,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> Result<Self> {
        Self::create_retained_with_options(app_root, id, size_mib, key, options)
            .map_err(RetainedVolumeFailure::into_legacy_error)
    }

    /// Reopen only settled ownership. Interrupted operations require explicit read-only reconciliation.
    pub fn open(app_root: &Path, id: Uuid) -> Result<Self> {
        Self::open_with_options(app_root, id, &VolumeOperationOptions::default())
    }

    pub fn open_with_options(
        app_root: &Path,
        id: Uuid,
        options: &VolumeOperationOptions,
    ) -> Result<Self> {
        let context = Context::new(options)?;
        let mut volume = Self::load_owned(app_root, id)?;
        if volume.manifest.pending.is_some()
            || !matches!(
                volume.manifest.state,
                VolumeLifecycleState::Unverified
                    | VolumeLifecycleState::Detached
                    | VolumeLifecycleState::Mounted
            )
        {
            return Err(Error::ReconciliationRequired);
        }
        volume.verify_image(&context)?;
        let state = if volume.inspect_mount(&context)?.is_some() {
            VolumeLifecycleState::Mounted
        } else {
            VolumeLifecycleState::Detached
        };
        volume.settle(state)?;
        Ok(volume)
    }

    fn load_owned(app_root: &Path, id: Uuid) -> Result<Self> {
        let (root, marker) = owned_root(app_root)?;
        let container = Root::open(&root.path.join(id.to_string()))?;
        private_directory(&container)?;
        let lease = open_lease(&container.path)?;
        let manifest: Manifest = read_json(&container.path.join(MANIFEST))?;
        if !(1..=2).contains(&manifest.version)
            || manifest.id != id
            || manifest.root_id != marker.id
            || manifest.container_identity != safe_fs::identity(&container.directory.metadata()?)
        {
            return Err(Error::VolumeIdentity);
        }
        Ok(Self {
            root,
            container,
            manifest,
            _lease: lease,
        })
    }

    pub fn status(app_root: &Path, id: Uuid) -> Result<VolumeStatus> {
        Ok(Self::load_owned(app_root, id)?.durable_status())
    }

    pub fn durable_status(&self) -> VolumeStatus {
        VolumeStatus {
            id: self.manifest.id,
            state: self.manifest.state,
            pending_operation: self
                .manifest
                .pending
                .as_ref()
                .map(|operation| operation.operation),
            operation_id: self.manifest.pending.as_ref().map(|operation| operation.id),
            volume_uuid: self.manifest.volume_uuid.clone(),
        }
    }

    /// Reconcile observations only. This operation never creates, attaches, detaches or deletes anything.
    pub fn reconcile(app_root: &Path, id: Uuid) -> Result<VolumeReconciliation> {
        Self::reconcile_with_options(app_root, id, &VolumeOperationOptions::default())
    }

    pub fn reconcile_with_options(
        app_root: &Path,
        id: Uuid,
        options: &VolumeOperationOptions,
    ) -> Result<VolumeReconciliation> {
        let context = Context::new(options)?;
        let mut volume = Self::load_owned(app_root, id)?;
        if volume.manifest.image_identity.is_none() {
            // A create whose successful exit/identity was never recorded cannot safely adopt a file.
            volume.mark_uncertain()?;
            return Ok(VolumeReconciliation {
                status: volume.durable_status(),
                settled: false,
            });
        }
        volume.verify_image(&context)?;
        let mounted = volume.inspect_mount(&context)?;
        if let Some(identity) = &mounted {
            volume.record_mount_uuid(&identity.volume_uuid)?;
        }
        volume.settle(if mounted.is_some() {
            VolumeLifecycleState::Mounted
        } else {
            VolumeLifecycleState::Detached
        })?;
        Ok(VolumeReconciliation {
            status: volume.durable_status(),
            settled: true,
        })
    }

    fn persist_manifest(&self) -> Result<()> {
        self.root.verify()?;
        self.container.verify()?;
        let mut temporary = tempfile::NamedTempFile::new_in(&self.container.path)?;
        serde_json::to_writer(temporary.as_file_mut(), &self.manifest)?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(self.container.path.join(MANIFEST))
            .map_err(|error| Error::Io(error.error))?;
        self.container.directory.sync_all()?;
        self.container.verify()?;
        Ok(())
    }

    fn begin(&mut self, operation: VolumeMutation) -> Result<()> {
        if self.manifest.pending.is_some() {
            return Err(Error::ReconciliationRequired);
        }
        self.manifest.pending = Some(PendingOperation {
            id: Uuid::new_v4(),
            operation,
        });
        self.manifest.state = match operation {
            VolumeMutation::Create => VolumeLifecycleState::Creating,
            VolumeMutation::Attach => VolumeLifecycleState::Attaching,
            VolumeMutation::Detach => VolumeLifecycleState::Detaching,
        };
        self.persist_manifest()
    }

    fn mark_uncertain(&mut self) -> Result<()> {
        self.manifest.state = VolumeLifecycleState::ReconciliationRequired;
        self.persist_manifest()
    }

    fn settle(&mut self, state: VolumeLifecycleState) -> Result<()> {
        let previous = self.manifest.clone();
        self.manifest.version = 2;
        self.manifest.state = state;
        self.manifest.pending = None;
        if let Err(error) = self.persist_manifest() {
            // A failed completion publication must not discard the original operation ID.
            self.manifest = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn image_path(&self) -> PathBuf {
        self.container.path.join(IMAGE)
    }
    pub fn mount_path(&self) -> PathBuf {
        self.container.path.join("mounted")
    }
    pub fn id(&self) -> Uuid {
        self.manifest.id
    }

    fn verify_image_identity(&self) -> Result<()> {
        self.root.verify()?;
        self.container.verify()?;
        if safe_fs::identity(&regular_private_file(&self.image_path())?.metadata()?)
            != self
                .manifest
                .image_identity
                .ok_or(Error::ReconciliationRequired)?
        {
            return Err(Error::VolumeIdentity);
        }
        Ok(())
    }

    fn verify_image(&self, context: &Context) -> Result<()> {
        self.verify_image_identity()?;
        // An attached image may be exclusively held by DiskImages, so isencrypted can fail busy.
        // For that state, inspect_mount validates hdiutil's live image-encrypted flag instead.
        if self.inspect_mount(context)?.is_none() {
            verify_encrypted(&self.image_path(), context)?;
        }
        Ok(())
    }

    /// Unlock or reclaim an already mounted, exactly matching app-owned image at its stable path.
    pub fn attach(self, key: &[u8; 32]) -> Result<MountedVolume> {
        self.attach_with_options(key, &VolumeOperationOptions::default())
    }

    /// Reclaim an observed mounted image without issuing an attach command. The caller first
    /// reconciles any interrupted lifecycle operation and keeps this handle's exclusive lease.
    pub fn reclaim_mounted_with_options(
        mut self,
        options: &VolumeOperationOptions,
    ) -> Result<Option<MountedVolume>> {
        let context = Context::new(options)?;
        if self.manifest.pending.is_some() {
            return Err(Error::ReconciliationRequired);
        }
        self.verify_image(&context)?;
        let Some(identity) = self.inspect_mount(&context)? else {
            return Ok(None);
        };
        self.record_mount_uuid(&identity.volume_uuid)?;
        self.settle(VolumeLifecycleState::Mounted)?;
        Ok(Some(MountedVolume {
            volume: self,
            identity,
        }))
    }

    pub fn attach_with_options(
        self,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> Result<MountedVolume> {
        self.attach_retained_with_options(key, options)
            .map_err(RetainedVolumeFailure::into_legacy_error)
    }

    fn record_mount_uuid(&mut self, uuid: &str) -> Result<()> {
        if self
            .manifest
            .volume_uuid
            .as_deref()
            .is_some_and(|expected| expected != uuid)
        {
            return Err(Error::VolumeIdentity);
        }
        if self.manifest.volume_uuid.is_none() {
            self.manifest.volume_uuid = Some(uuid.into());
            self.persist_manifest()?;
        }
        Ok(())
    }

    fn inspect_mount(&self, context: &Context) -> Result<Option<MountIdentity>> {
        let output = command(
            "/usr/bin/hdiutil",
            &["info".into(), "-plist".into()],
            None,
            context,
        )?;
        let info = plist::Value::from_reader_xml(output.as_slice())?;
        let images = info
            .as_dictionary()
            .and_then(|value| value.get("images"))
            .and_then(plist::Value::as_array)
            .ok_or(Error::VolumeIdentity)?;
        let expected = self.image_path();
        let mut found = None;
        for image in images {
            let dictionary = image.as_dictionary().ok_or(Error::VolumeIdentity)?;
            let path = dictionary
                .get("image-path")
                .and_then(plist::Value::as_string)
                .ok_or(Error::VolumeIdentity)?;
            if Path::new(path) != expected {
                continue;
            }
            if dictionary
                .get("image-encrypted")
                .and_then(plist::Value::as_boolean)
                != Some(true)
                || dictionary
                    .get("owner-uid")
                    .and_then(plist::Value::as_unsigned_integer)
                    != Some(unsafe { libc::geteuid() } as u64)
            {
                return Err(Error::VolumeIdentity);
            }
            if found.is_some() {
                return Err(Error::VolumeIdentity);
            }
            let entities = dictionary
                .get("system-entities")
                .and_then(plist::Value::as_array)
                .ok_or(Error::VolumeIdentity)?;
            let mounted: Vec<_> = entities
                .iter()
                .filter_map(plist::Value::as_dictionary)
                .filter(|entry| entry.contains_key("mount-point"))
                .collect();
            if mounted.len() != 1 {
                return Err(Error::VolumeIdentity);
            }
            let mount = mounted[0];
            let mountpoint = PathBuf::from(
                mount
                    .get("mount-point")
                    .and_then(plist::Value::as_string)
                    .ok_or(Error::VolumeIdentity)?,
            );
            let device = mount
                .get("dev-entry")
                .and_then(plist::Value::as_string)
                .ok_or(Error::VolumeIdentity)?
                .to_owned();
            if mountpoint != self.mount_path()
                || !device.starts_with("/dev/disk")
                || device.chars().any(char::is_whitespace)
            {
                return Err(Error::VolumeIdentity);
            }
            let disk = command(
                "/usr/sbin/diskutil",
                &["info".into(), "-plist".into(), device.clone().into()],
                None,
                context,
            )?;
            let disk = plist::Value::from_reader_xml(disk.as_slice())?;
            let disk = disk.as_dictionary().ok_or(Error::VolumeIdentity)?;
            if disk.get("FilesystemType").and_then(plist::Value::as_string) != Some("apfs")
                || disk.get("MountPoint").and_then(plist::Value::as_string) != mountpoint.to_str()
                || disk.get("DeviceNode").and_then(plist::Value::as_string) != Some(device.as_str())
            {
                return Err(Error::VolumeIdentity);
            }
            let volume_uuid = disk
                .get("VolumeUUID")
                .and_then(plist::Value::as_string)
                .ok_or(Error::VolumeIdentity)?
                .to_owned();
            Uuid::parse_str(&volume_uuid).map_err(|_| Error::VolumeIdentity)?;
            if self
                .manifest
                .volume_uuid
                .as_ref()
                .is_some_and(|expected| expected != &volume_uuid)
            {
                return Err(Error::VolumeIdentity);
            }
            let metadata = fs::symlink_metadata(&mountpoint)?;
            if !metadata.is_dir()
                || metadata.file_type().is_symlink()
                || metadata.dev() == self.container.directory.metadata()?.dev()
            {
                return Err(Error::VolumeIdentity);
            }
            found = Some(MountIdentity {
                device,
                mountpoint,
                volume_uuid,
            });
        }
        Ok(found)
    }
}

impl MountedVolume {
    /// Check retained application/image identities and the local mount path without
    /// running native observers. This must follow a fresh bounded native preflight;
    /// it is not independent evidence of encryption, mount provenance or quiescence.
    pub fn verify_local_identity(&self) -> Result<()> {
        self.volume.verify_image_identity()?;
        let metadata = fs::symlink_metadata(&self.identity.mountpoint)?;
        if !metadata.is_dir()
            || metadata.file_type().is_symlink()
            || metadata.dev() == self.volume.container.directory.metadata()?.dev()
        {
            return Err(Error::VolumeIdentity);
        }
        Ok(())
    }

    pub fn durable_status(&self) -> VolumeStatus {
        self.volume.durable_status()
    }

    pub fn mount_path(&self) -> &Path {
        &self.identity.mountpoint
    }
    pub fn volume_uuid(&self) -> &str {
        &self.identity.volume_uuid
    }
    pub fn image_path(&self) -> PathBuf {
        self.volume.image_path()
    }

    pub fn verify(&self) -> Result<()> {
        self.verify_with_options(&VolumeOperationOptions::default())
    }

    pub fn verify_with_options(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.verify_context(&Context::new(options)?)
    }

    fn verify_context(&self, context: &Context) -> Result<()> {
        self.volume.verify_image(context)?;
        if self.volume.inspect_mount(context)?.as_ref() != Some(&self.identity) {
            return Err(Error::VolumeIdentity);
        }
        Ok(())
    }

    /// Call only after all managed writers have stopped. Busy/uncertain outcomes require reconciliation.
    pub fn detach(self) -> Result<WorkspaceVolume> {
        self.detach_with_options(&VolumeOperationOptions::default())
    }

    pub fn detach_with_options(
        mut self,
        options: &VolumeOperationOptions,
    ) -> Result<WorkspaceVolume> {
        let context = Context::new(options)?;
        self.verify_context(&context)?;
        context.check()?;
        self.volume.begin(VolumeMutation::Detach)?;
        let outcome = (|| {
            command(
                "/usr/bin/hdiutil",
                &["detach".into(), self.identity.device.as_str().into()],
                None,
                &context,
            )?;
            if self.volume.inspect_mount(&context)?.is_some() {
                return Err(Error::VolumeIdentity);
            }
            self.volume.verify_image(&context)?;
            regular_private_file(&self.volume.image_path())?.sync_all()?;
            self.volume.settle(VolumeLifecycleState::Detached)
        })();
        if let Err(error) = outcome {
            self.volume.mark_uncertain()?;
            return Err(error);
        }
        Ok(self.volume)
    }
}

fn owned_root(path: &Path) -> Result<(Root, RootMarker)> {
    let root = Root::open(path)?;
    private_directory(&root)?;
    let marker: RootMarker = read_json(&root.path.join(ROOT_MARKER))?;
    if marker.version != 1 {
        return Err(Error::VolumeIdentity);
    }
    Ok((root, marker))
}

fn private_directory(root: &Root) -> Result<()> {
    let metadata = root.directory.metadata()?;
    if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
        return Err(Error::VolumeIdentity);
    }
    Ok(())
}

fn regular_private_file(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(Error::VolumeIdentity);
    }
    Ok(file)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let mut bytes = Vec::new();
    regular_private_file(path)?
        .take(16 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 16 * 1024 {
        return Err(Error::VolumeIdentity);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn write_new_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    serde_json::to_writer(&mut file, value)?;
    file.sync_all()?;
    Ok(())
}

fn open_lease(container: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(container.join("lifecycle.lock"))?;
    file.try_lock_exclusive()?;
    Ok(file)
}

fn verify_encrypted(image: &Path, context: &Context) -> Result<()> {
    let output = command(
        "/usr/bin/hdiutil",
        &[
            "isencrypted".into(),
            image.as_os_str().into(),
            "-plist".into(),
        ],
        None,
        context,
    )?;
    let value = plist::Value::from_reader_xml(output.as_slice())?;
    if value
        .as_dictionary()
        .and_then(|value| value.get("encrypted"))
        .and_then(plist::Value::as_boolean)
        != Some(true)
    {
        return Err(Error::VolumeIdentity);
    }
    Ok(())
}

fn command(
    program: &str,
    args: &[OsString],
    key: Option<&[u8; 32]>,
    context: &Context,
) -> Result<Vec<u8>> {
    #[cfg(not(target_os = "macos"))]
    return Err(Error::Unsupported(
        "encrypted APFS lifecycle requires macOS".into(),
    ));
    #[cfg(target_os = "macos")]
    helper::run(program, args, key, context)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::RngCore;
    use std::io::Write;
    use zeroize::Zeroizing;

    fn synthetic_volume(root_path: &Path, id: Uuid, registered_image: bool) -> WorkspaceVolume {
        WorkspaceVolume::initialize_root(root_path).unwrap();
        let (root, marker) = owned_root(root_path).unwrap();
        let directory = root.path.join(id.to_string());
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let container = Root::open(&directory).unwrap();
        let lease = open_lease(&directory).unwrap();
        let image_identity = if registered_image {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(directory.join(IMAGE))
                .unwrap();
            file.write_all(b"synthetic state-machine fixture, not a disk image")
                .unwrap();
            file.sync_all().unwrap();
            Some(safe_fs::identity(&file.metadata().unwrap()))
        } else {
            None
        };
        let manifest = Manifest {
            version: 2,
            id,
            root_id: marker.id,
            container_identity: safe_fs::identity(&container.directory.metadata().unwrap()),
            image_identity,
            volume_uuid: None,
            state: VolumeLifecycleState::Detached,
            pending: None,
        };
        write_new_json(&directory.join(MANIFEST), &manifest).unwrap();
        container.directory.sync_all().unwrap();
        WorkspaceVolume {
            root,
            container,
            manifest,
            _lease: lease,
        }
    }

    #[test]
    fn interrupted_create_keeps_identity_and_cannot_adopt_an_unregistered_file() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("owned");
        let id = Uuid::new_v4();
        let mut volume = synthetic_volume(&root, id, false);
        volume.begin(VolumeMutation::Create).unwrap();
        let operation_id = volume.durable_status().operation_id;
        drop(volume); // Represents restart with the already fsynced intent.
        assert_eq!(
            WorkspaceVolume::status(&root, id).unwrap().state,
            VolumeLifecycleState::Creating
        );
        assert!(matches!(
            WorkspaceVolume::open(&root, id),
            Err(Error::ReconciliationRequired)
        ));
        let report = WorkspaceVolume::reconcile(&root, id).unwrap();
        assert!(!report.settled);
        assert_eq!(report.status.operation_id, operation_id);
        assert_eq!(
            report.status.state,
            VolumeLifecycleState::ReconciliationRequired
        );
        assert!(!root.join(id.to_string()).join(IMAGE).exists());
    }

    #[test]
    fn timeout_preserves_the_pending_operation_and_failed_completion_retains_its_id() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("owned");
        let id = Uuid::new_v4();
        let mut volume = synthetic_volume(&root, id, true);
        volume.begin(VolumeMutation::Attach).unwrap();
        let operation_id = volume.durable_status().operation_id;
        let context = Context::new(&VolumeOperationOptions {
            timeout: std::time::Duration::from_millis(50),
            ..Default::default()
        })
        .unwrap();
        assert!(matches!(
            helper::run("/bin/sh", &["-c".into(), "sleep 30".into()], None, &context),
            Err(Error::HelperInterrupted(
                crate::HelperInterruption::TimedOut
            ))
        ));
        volume.mark_uncertain().unwrap();
        // A replacement manifest directory forces completion publication to fail safely.
        let manifest_path = volume.container.path.join(MANIFEST);
        fs::rename(
            &manifest_path,
            volume.container.path.join("previous-manifest.json"),
        )
        .unwrap();
        fs::create_dir(&manifest_path).unwrap();
        assert!(volume.settle(VolumeLifecycleState::Mounted).is_err());
        assert_eq!(volume.durable_status().operation_id, operation_id);
        fs::remove_dir(&manifest_path).unwrap();
        fs::rename(
            volume.container.path.join("previous-manifest.json"),
            &manifest_path,
        )
        .unwrap();
        drop(volume);
        let status = WorkspaceVolume::status(&root, id).unwrap();
        assert_eq!(status.state, VolumeLifecycleState::ReconciliationRequired);
        assert_eq!(status.pending_operation, Some(VolumeMutation::Attach));
        assert_eq!(status.operation_id, operation_id);
    }

    #[test]
    fn sigkill_after_a_durable_intent_is_visible_on_reopen() {
        let temporary = tempfile::tempdir().unwrap();
        let fixture = temporary.path().join("owned");
        let context = Context::new(&VolumeOperationOptions {
            timeout: std::time::Duration::from_secs(5),
            ..Default::default()
        })
        .unwrap();
        let result = helper::run("/bin/sh", &["-c".into(),
            "CODESWITCH_LIFECYCLE_FIXTURE=\"$1\" exec \"$2\" --ignored --exact volume::tests::pending_intent_crash_child --nocapture".into(),
            "fixture".into(), fixture.into_os_string(), std::env::current_exe().unwrap().into_os_string()], None, &context);
        assert!(
            matches!(result, Err(Error::VolumeCommand(ref diagnostic)) if diagnostic.ends_with("signal 9"))
        );
        let id = Uuid::nil();
        let status = WorkspaceVolume::status(&temporary.path().join("owned"), id).unwrap();
        assert_eq!(status.state, VolumeLifecycleState::Detaching);
        assert_eq!(status.pending_operation, Some(VolumeMutation::Detach));
        assert!(status.operation_id.is_some());
        assert!(matches!(
            WorkspaceVolume::open(&temporary.path().join("owned"), id),
            Err(Error::ReconciliationRequired)
        ));
    }

    #[test]
    #[ignore = "Internal child entry point; only invoked with a generated synthetic fixture path"]
    fn pending_intent_crash_child() {
        let Some(root) = std::env::var_os("CODESWITCH_LIFECYCLE_FIXTURE") else {
            return;
        };
        let mut volume = synthetic_volume(Path::new(&root), Uuid::nil(), true);
        volume.begin(VolumeMutation::Detach).unwrap();
        unsafe {
            libc::kill(libc::getpid(), libc::SIGKILL);
        }
        panic!("SIGKILL unexpectedly returned");
    }

    #[test]
    fn arbitrary_roots_and_symlinked_markers_are_not_adopted() {
        let temporary = tempfile::tempdir().unwrap();
        assert!(WorkspaceVolume::open(temporary.path(), Uuid::new_v4()).is_err());
        assert!(WorkspaceVolume::initialize_root(temporary.path()).is_err());
        let root = temporary.path().join("owned");
        WorkspaceVolume::initialize_root(&root).unwrap();
        fs::remove_file(root.join(ROOT_MARKER)).unwrap();
        std::os::unix::fs::symlink("/dev/null", root.join(ROOT_MARKER)).unwrap();
        assert!(WorkspaceVolume::open(&root, Uuid::new_v4()).is_err());
    }

    #[test]
    #[ignore = "Creates one app-owned 256 MiB encrypted APFS sparse image; opt-in macOS integration fixture"]
    fn encrypted_apfs_fixture_roundtrip() {
        // Retain the fixture on failure; TempDir drop must never remove a possibly mounted image.
        let fixture = tempfile::Builder::new()
            .prefix("codeswitch-apfs-fixture-")
            .tempdir()
            .unwrap()
            .keep();
        eprintln!("APFS fixture artifacts: {}", fixture.display());
        let root = fixture.join("owned-root");
        WorkspaceVolume::initialize_root(&root).unwrap();
        let id = Uuid::new_v4();
        let mut key = Zeroizing::new([0u8; 32]);
        rand::rngs::OsRng.fill_bytes(key.as_mut());
        let volume = WorkspaceVolume::create(&root, id, 256, &key).unwrap();
        let image = volume.image_path();
        let mounted = volume.attach(&key).unwrap();
        mounted.verify().unwrap();
        let mount_path = mounted.mount_path().to_path_buf();
        let volume_uuid = mounted.volume_uuid().to_owned();
        let marker = format!("SYNTHETIC_ENCRYPTION_FIXTURE_{}_END", Uuid::new_v4());
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(mount_path.join("fixture.txt"))
            .unwrap();
        file.write_all(marker.as_bytes()).unwrap();
        file.sync_all().unwrap();
        drop(file);
        let volume = mounted.detach().unwrap();
        drop(volume);
        assert!(!mount_path.join("fixture.txt").exists());
        let bytes = fs::read(&image).unwrap();
        assert!(!bytes
            .windows(marker.len())
            .any(|window| window == marker.as_bytes()));
        let volume = WorkspaceVolume::open(&root, id).unwrap();
        assert!(
            volume.attach(&[0x99; 32]).is_err(),
            "wrong key attached an unmounted encrypted image"
        );
        assert!(matches!(
            WorkspaceVolume::open(&root, id),
            Err(Error::ReconciliationRequired)
        ));
        let report = WorkspaceVolume::reconcile(&root, id).unwrap();
        assert!(report.settled);
        assert_eq!(report.status.state, VolumeLifecycleState::Detached);
        let mounted = WorkspaceVolume::open(&root, id)
            .unwrap()
            .attach(&key)
            .unwrap();
        assert_eq!(mounted.mount_path(), mount_path);
        assert_eq!(mounted.volume_uuid(), volume_uuid);
        assert_eq!(
            fs::read_to_string(mounted.mount_path().join("fixture.txt")).unwrap(),
            marker
        );
        // Simulate coordinator handle loss, not process containment: open reclaims only the same image.
        drop(mounted);
        let reclaimed = WorkspaceVolume::open(&root, id)
            .unwrap()
            .attach(&key)
            .unwrap();
        reclaimed.verify().unwrap();
        drop(reclaimed.detach().unwrap());
        assert!(!mount_path.join("fixture.txt").exists());
        eprintln!("APFS fixture passed: encryption, wrong-key failure, stable path/UUID, explicit detach, matching-image reclaim");
    }
}
