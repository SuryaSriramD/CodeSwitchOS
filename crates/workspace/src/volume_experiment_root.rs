//! Fresh fixed experiment root, anchored to the caller's original app directory.
use super::*;
use crate::VolumeCancellation;
use std::{
    ffi::CString,
    io::Write,
    os::fd::{AsRawFd, FromRawFd},
};

const CHILD: &str = "qualification-experiment-volumes";

/// Observed physical identities only; deserialization creates no held owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentRootObservation {
    pub marker_id: Uuid,
    pub parent_device: u64,
    pub parent_inode: u64,
    pub device: u64,
    pub inode: u64,
}

/// Original fresh root only. No reopen, adoption, cleanup or conversion API.
pub struct ExperimentVolumeRoot {
    parent: Root,
    root: Root,
    marker_file: File,
    marker: RootMarker,
}
#[derive(Default)]
struct PartialRoot {
    parent: Option<Root>,
    root: Option<Root>,
    marker_file: Option<File>,
    marker: Option<RootMarker>,
    mutation_may_have_started: bool,
}
/// Quarantines original parent/partial descriptors on failure; Drop only closes.
pub struct ExperimentVolumeRootFailure {
    error: Error,
    held: Box<PartialRoot>,
}
impl std::fmt::Debug for ExperimentVolumeRootFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExperimentVolumeRootFailure")
            .field("error", &self.error)
            .field("parent_held", &self.parent_held())
            .field("root_held", &self.root_held())
            .field(
                "mutation_may_have_started",
                &self.mutation_may_have_started(),
            )
            .finish_non_exhaustive()
    }
}
impl ExperimentVolumeRootFailure {
    pub fn error(&self) -> &Error {
        &self.error
    }
    pub fn parent_held(&self) -> bool {
        self.held.parent.is_some()
    }
    pub fn root_held(&self) -> bool {
        self.held.root.is_some()
    }
    pub fn mutation_may_have_started(&self) -> bool {
        self.held.mutation_may_have_started
    }
}
impl ExperimentVolumeRoot {
    /// The caller must retain the actual application lock and authenticate its
    /// original application directory. This creates no reservation authority.
    pub fn create_from_held_parent(
        path: &Path,
        directory: &File,
        stop: &VolumeCancellation,
    ) -> std::result::Result<Self, ExperimentVolumeRootFailure> {
        Self::create_controlled(path, directory, stop, |_| Ok(()))
    }
    fn create_controlled(
        path: &Path,
        directory: &File,
        stop: &VolumeCancellation,
        mut boundary: impl FnMut(&str) -> Result<()>,
    ) -> std::result::Result<Self, ExperimentVolumeRootFailure> {
        let mut held = PartialRoot::default();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
            // Clone before validation so failures retain every acquired anchor.
            held.parent = Some(Root {
                path: path.to_owned(),
                directory: directory.try_clone()?,
            });
            check(stop)?;
            let parent = held.parent.as_ref().unwrap();
            verify_private(parent)?;
            let name = CString::new(CHILD).expect("fixed child");
            boundary("beforeMkdir")?;
            check(stop)?;
            held.mutation_may_have_started = true;
            if unsafe { libc::mkdirat(parent.directory.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            boundary("afterMkdir")?;
            check(stop)?;
            let fd = unsafe {
                libc::openat(
                    parent.directory.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            held.root = Some(Root {
                path: path.join(CHILD),
                directory: unsafe { File::from_raw_fd(fd) },
            });
            boundary("rootHeld")?;
            let root = held.root.as_ref().unwrap();
            verify_relation(parent, root)?;
            let marker_name = CString::new(ROOT_MARKER).expect("fixed marker");
            check(stop)?;
            let fd = unsafe {
                libc::openat(
                    root.directory.as_raw_fd(),
                    marker_name.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600 as libc::c_uint,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            held.marker_file = Some(unsafe { File::from_raw_fd(fd) });
            held.marker = Some(RootMarker {
                version: 1,
                id: Uuid::new_v4(),
            });
            boundary("markerHeld")?;
            let bytes = serde_json::to_vec(held.marker.as_ref().unwrap())?;
            let file = held.marker_file.as_mut().unwrap();
            let mut remaining = bytes.as_slice();
            while !remaining.is_empty() {
                check(stop)?;
                match file.write(remaining) {
                    Ok(0) => return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into()),
                    Ok(count) => remaining = &remaining[count..],
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error.into()),
                }
            }
            check(stop)?;
            file.sync_all()?;
            boundary("markerWritten")?;
            check(stop)?;
            root.directory.sync_all()?;
            check(stop)?;
            parent.directory.sync_all()?;
            verify_relation(parent, root)?;
            verify_marker(root, file, &bytes)?;
            check(stop)
        }))
        .unwrap_or_else(|_| {
            Err(Error::Unsupported(
                "experiment root interrupted with retained resources".into(),
            ))
        });
        match result {
            Err(error) => Err(ExperimentVolumeRootFailure {
                error,
                held: Box::new(held),
            }),
            Ok(()) => Ok(Self {
                parent: held.parent.take().unwrap(),
                root: held.root.take().unwrap(),
                marker_file: held.marker_file.take().unwrap(),
                marker: held.marker.take().unwrap(),
            }),
        }
    }
    pub fn path(&self) -> &Path {
        &self.root.path
    }
    pub fn verify(&self, stop: &VolumeCancellation) -> Result<ExperimentRootObservation> {
        check(stop)?;
        verify_relation(&self.parent, &self.root)?;
        verify_marker(
            &self.root,
            &self.marker_file,
            &serde_json::to_vec(&self.marker)?,
        )?;
        check(stop)?;
        let parent = self.parent.directory.metadata()?;
        let root = self.root.directory.metadata()?;
        Ok(ExperimentRootObservation {
            marker_id: self.marker.id,
            parent_device: parent.dev(),
            parent_inode: parent.ino(),
            device: root.dev(),
            inode: root.ino(),
        })
    }
    /// Uses the exact original root descriptor and marker; never reopens a
    /// saved root. Native helper paths still need before/after identity checks.
    pub fn create_volume_retained(
        &self,
        id: Uuid,
        size_mib: u64,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> std::result::Result<WorkspaceVolume, RetainedVolumeFailure> {
        WorkspaceVolume::create_retained_with_root(
            || self.cloned_original_root(&options.cancellation),
            id,
            size_mib,
            key,
            options,
        )
    }
    fn cloned_original_root(&self, stop: &VolumeCancellation) -> Result<(Root, RootMarker)> {
        self.verify(stop)?;
        Ok((
            Root {
                path: self.root.path.clone(),
                directory: self.root.directory.try_clone()?,
            },
            RootMarker {
                version: self.marker.version,
                id: self.marker.id,
            },
        ))
    }
}
fn check(stop: &VolumeCancellation) -> Result<()> {
    if stop.is_cancelled() {
        return Err(Error::HelperInterrupted(
            crate::HelperInterruption::Cancelled,
        ));
    }
    Ok(())
}
fn verify_private(root: &Root) -> Result<()> {
    if !root.path.is_absolute() || root.path.canonicalize()? != root.path {
        return Err(Error::VolumeIdentity);
    }
    root.verify()?;
    let m = root.directory.metadata()?;
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o7777 != 0o700 {
        return Err(Error::VolumeIdentity);
    }
    Ok(())
}
fn verify_relation(parent: &Root, root: &Root) -> Result<()> {
    verify_private(parent)?;
    verify_private(root)?;
    if root.path != parent.path.join(CHILD)
        || root.directory.metadata()?.dev() != parent.directory.metadata()?.dev()
    {
        return Err(Error::VolumeIdentity);
    }
    let name = CString::new(CHILD).expect("fixed child");
    let fd = unsafe {
        libc::openat(
            parent.directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let current = unsafe { File::from_raw_fd(fd) };
    if safe_fs::identity(&current.metadata()?) != safe_fs::identity(&root.directory.metadata()?) {
        return Err(Error::VolumeIdentity);
    }
    Ok(())
}
fn verify_marker(root: &Root, original: &File, bytes: &[u8]) -> Result<()> {
    verify_marker_controlled(root, original, bytes, || Ok(()))
}
fn verify_marker_controlled(
    root: &Root,
    original: &File,
    bytes: &[u8],
    before_read: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let m = original.metadata()?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o7777 != 0o600
        || m.nlink() != 1
        || m.dev() != root.directory.metadata()?.dev()
        || m.len() != bytes.len() as u64
    {
        return Err(Error::VolumeIdentity);
    }
    let name = CString::new(ROOT_MARKER).expect("fixed marker");
    let fd = unsafe {
        libc::openat(
            root.directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    let before = file.metadata()?;
    if safe_fs::identity(&before) != safe_fs::identity(&m) {
        return Err(Error::VolumeIdentity);
    }
    before_read()?;
    let mut observed = Vec::new();
    (&mut file)
        .take(bytes.len() as u64 + 1)
        .read_to_end(&mut observed)?;
    let after = file.metadata()?;
    let stamp = |m: &fs::Metadata| {
        (
            m.dev(),
            m.ino(),
            m.mode(),
            m.uid(),
            m.nlink(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    };
    let mut final_entry = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            root.directory.as_raw_fd(),
            name.as_ptr(),
            final_entry.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(Error::VolumeIdentity);
    }
    let final_entry = unsafe { final_entry.assume_init() };
    if observed != bytes
        || stamp(&before) != stamp(&after)
        || final_entry.st_dev as u64 != m.dev()
        || final_entry.st_ino != m.ino()
    {
        return Err(Error::VolumeIdentity);
    }
    Ok(())
}

#[cfg(test)]
#[path = "volume_experiment_root_tests.rs"]
mod tests;
