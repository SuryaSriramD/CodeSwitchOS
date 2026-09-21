//! Own the inherited cwd descriptor until the action has stopped. The core
//! separately owns mounted-volume, ancestry and execution authority checks.
use crate::protocol::{InheritedDirectory, RunnerDirectoryIdentity};
use std::{
    fs::{self, File, Metadata},
    io,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::Path,
    time::UNIX_EPOCH,
};

pub(crate) struct HeldDirectory {
    directory: File,
    identity: RunnerDirectoryIdentity,
}

impl HeldDirectory {
    pub(crate) fn for_launch(fd: BorrowedFd<'_>, path: &Path) -> io::Result<Self> {
        let directory = File::from(fd.try_clone_to_owned()?);
        let held = Self {
            identity: identity(&directory.metadata()?)?,
            directory,
        };
        held.verify(path)?;
        Ok(held)
    }

    /// Called once by the single-threaded helper, only after a StartAnchored
    /// frame on its inherited control pipe. No directory is opened by path.
    pub(crate) fn from_inherited(inherited: InheritedDirectory, path: &Path) -> io::Result<Self> {
        if inherited.descriptor < 3 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Validate before assuming ownership. No other thread closes descriptors
        // in this helper and a second Start is rejected before reaching here.
        let flags = unsafe { libc::fcntl(inherited.descriptor, libc::F_GETFD) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        let directory = unsafe { File::from_raw_fd(inherited.descriptor) };
        // The provider inherits its cwd, not a handle to the helper's directory.
        if unsafe {
            libc::fcntl(
                directory.as_raw_fd(),
                libc::F_SETFD,
                flags | libc::FD_CLOEXEC,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        let held = Self {
            directory,
            identity: inherited.identity,
        };
        held.verify(path)?;
        Ok(held)
    }

    pub(crate) fn descriptor(&self) -> InheritedDirectory {
        InheritedDirectory {
            descriptor: self.directory.as_raw_fd(),
            identity: self.identity.clone(),
        }
    }

    pub(crate) fn fd(&self) -> BorrowedFd<'_> {
        self.directory.as_fd()
    }

    pub(crate) fn verify(&self, path: &Path) -> io::Result<()> {
        // Reject a leaf symlink; complete ancestry validation belongs to the
        // borrowed managed-workspace handle in the core. A later replacement
        // cannot redirect spawn: the actual child uses fchdir on this object.
        if identity(&self.directory.metadata()?)? != self.identity
            || identity(&fs::symlink_metadata(path)?)? != self.identity
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }
}

fn identity(metadata: &Metadata) -> io::Result<RunnerDirectoryIdentity> {
    if !metadata.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let created_ns = u64::try_from(
        metadata
            .created()?
            .duration_since(UNIX_EPOCH)
            .map_err(|_| io::ErrorKind::InvalidData)?
            .as_nanos(),
    )
    .map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(RunnerDirectoryIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        created_ns,
    })
}
