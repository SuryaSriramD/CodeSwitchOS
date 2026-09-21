//! A held physical directory identity for the admission/submission boundary.
//!
//! This is not a writer grant, encrypted-volume provenance, or containment proof.
//! It holds the original object alive and checks both that object and its current
//! path ancestry. A later path-based operation still needs its own binding check;
//! this handle does not make another process's path lookup atomic.

use crate::execution::{PhysicalIdentity, PhysicalScope};
use crate::{Error, Result};
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::time::UNIX_EPOCH;

/// Private runtime handle. No serialization, cloning, or arbitrary command API.
#[derive(Debug)]
pub(crate) struct HeldAdmissionDirectory {
    scope: PhysicalScope,
    directory: File,
}

impl HeldAdmissionDirectory {
    pub(crate) fn directory_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        std::os::fd::AsFd::as_fd(&self.directory)
    }

    pub(crate) fn hold(scope: &PhysicalScope) -> Result<Self> {
        // Reject stale or noncanonical paths before opening. O_NOFOLLOW prevents
        // a leaf symlink substituted between this check and open from resolving.
        scope.verify()?;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&scope.canonical_path)
            .map_err(|_| rejected())?;
        let held = Self {
            scope: scope.clone(),
            directory,
        };
        // Match the held object and reobserve the full path after acquisition.
        held.verify()?;
        Ok(held)
    }

    pub(crate) fn verify(&self) -> Result<()> {
        if identity(&self.directory)? != self.scope.identity {
            return Err(rejected());
        }
        self.scope.verify()?;
        if identity(&self.directory)? != self.scope.identity {
            return Err(rejected());
        }
        Ok(())
    }
}

fn rejected() -> Error {
    Error::Permission(
        "Held execution directory changed or cannot be verified; reconciliation is required".into(),
    )
}

fn identity(directory: &File) -> Result<PhysicalIdentity> {
    let metadata = directory.metadata().map_err(|_| rejected())?;
    if !metadata.is_dir() {
        return Err(rejected());
    }
    let created_ns = u64::try_from(
        metadata
            .created()
            .map_err(|_| rejected())?
            .duration_since(UNIX_EPOCH)
            .map_err(|_| rejected())?
            .as_nanos(),
    )
    .map_err(|_| rejected())?;
    Ok(PhysicalIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        created_ns,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    // Produce fixture provenance from the real filesystem. Production scopes
    // come from the execution authority's recorded physical writer reservation.
    fn scope(root: &Path) -> PhysicalScope {
        let canonical_path = root.canonicalize().unwrap();
        let ancestors: Vec<_> = canonical_path
            .ancestors()
            .map(|path| identity(&File::open(path).unwrap()).unwrap())
            .collect();
        PhysicalScope {
            canonical_path,
            identity: ancestors[0].clone(),
            ancestors,
        }
    }

    #[test]
    fn stable_held_directory_allows_contents_to_change_without_changing_scope() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("workspace");
        fs::create_dir(&root).unwrap();
        let physical = scope(&root);
        let held = HeldAdmissionDirectory::hold(&physical).unwrap();
        fs::write(root.join("result.txt"), b"ordinary work").unwrap();
        held.verify().unwrap();
        assert_eq!(identity(&held.directory).unwrap(), physical.identity);
    }

    #[test]
    fn replacement_cannot_rebind_an_existing_held_directory() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("workspace");
        fs::create_dir(&root).unwrap();
        let physical = scope(&root);
        let held = HeldAdmissionDirectory::hold(&physical).unwrap();
        fs::rename(&root, temporary.path().join("original")).unwrap();
        fs::create_dir(&root).unwrap();
        assert_eq!(identity(&held.directory).unwrap(), physical.identity);
        assert!(held.verify().is_err());
        assert!(HeldAdmissionDirectory::hold(&physical).is_err());
    }

    #[test]
    fn parent_replacement_is_rejected_even_when_root_inode_is_unchanged() {
        let temporary = tempfile::tempdir().unwrap();
        let parent = temporary.path().join("parent");
        let root = parent.join("workspace");
        fs::create_dir_all(&root).unwrap();
        let physical = scope(&root);
        let held = HeldAdmissionDirectory::hold(&physical).unwrap();
        let old_parent = temporary.path().join("old-parent");
        fs::rename(&parent, &old_parent).unwrap();
        fs::create_dir(&parent).unwrap();
        fs::rename(old_parent.join("workspace"), &root).unwrap();
        assert_eq!(scope(&root).identity, physical.identity);
        assert!(held.verify().is_err());
    }

    #[test]
    fn renamed_root_and_symlink_alias_do_not_preserve_the_recorded_path() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("workspace");
        let moved = temporary.path().join("moved");
        fs::create_dir(&root).unwrap();
        let physical = scope(&root);
        let held = HeldAdmissionDirectory::hold(&physical).unwrap();
        fs::rename(&root, &moved).unwrap();
        assert!(held.verify().is_err());
        symlink(&moved, &root).unwrap();
        assert_eq!(scope(&moved).identity, physical.identity);
        assert!(held.verify().is_err());
        assert!(HeldAdmissionDirectory::hold(&physical).is_err());
    }

    #[test]
    fn device_inode_and_creation_provenance_are_all_required() {
        let temporary = tempfile::tempdir().unwrap();
        for field in 0..3 {
            let mut physical = scope(temporary.path());
            match field {
                0 => physical.identity.device ^= 1,
                1 => physical.identity.inode ^= 1,
                _ => physical.identity.created_ns ^= 1,
            }
            physical.ancestors[0] = physical.identity.clone();
            assert!(HeldAdmissionDirectory::hold(&physical).is_err());
        }
    }
}
