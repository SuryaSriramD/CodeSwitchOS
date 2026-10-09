//! One original mkdir/open attempt. A failed gate never owns the only copy of
//! an acquired descriptor: the actual preparation owner receives it first.
use super::{leaf, name, owned, persist, refusal, ArtifactStagingDirectory, PreparedTree};
use crate::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::PathBuf,
};
use uuid::Uuid;

pub(in crate::release_update) struct TreeCreation {
    parent: ArtifactStagingDirectory,
    request: Uuid,
    path: PathBuf,
    attempted: bool,
    created: bool,
    observed: Option<(u64, u64)>,
    root: Option<File>,
}
impl TreeCreation {
    pub(super) fn reserve(parent: &ArtifactStagingDirectory, request: Uuid) -> Result<Self> {
        let parent = parent.retained_clone()?;
        let path = parent.observation().path.join(leaf(request));
        Ok(Self {
            parent,
            request,
            path,
            attempted: false,
            created: false,
            observed: None,
            root: None,
        })
    }
    pub(super) fn create(
        &mut self,
        parent: &ArtifactStagingDirectory,
        tree: &mut Option<PreparedTree>,
    ) -> Result<()> {
        if self.attempted
            || self.created
            || self.observed.is_some()
            || self.root.is_some()
            || tree.is_some()
        {
            return Err(refusal("original release tree creation is already spent"));
        }
        self.attempted = true;
        self.parent.verify()?;
        parent.verify()?;
        if self.parent.observation() != parent.observation() {
            return Err(refusal("original release tree ancestor differs"));
        }
        let leaf = name(&leaf(self.request))?;
        // SAFETY: retained verified original ancestor and fixed UUID leaf.
        if unsafe { libc::mkdirat(self.parent.descriptor().as_raw_fd(), leaf.as_ptr(), 0o700) } != 0
        {
            return Err(persist(std::io::Error::last_os_error()));
        }
        self.created = true;
        // mkdirat returns no FD. Retain the path/ancestor even if observing or
        // opening the new leaf fails; neither failure permits adoption/retry.
        #[cfg(test)]
        checkpoint(Boundary::Created, &self.path)?;
        let mut before = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: valid output buffer; do not follow a replaced leaf symlink.
        if unsafe {
            libc::fstatat(
                self.parent.descriptor().as_raw_fd(),
                leaf.as_ptr(),
                before.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(persist(std::io::Error::last_os_error()));
        }
        let before = unsafe { before.assume_init() };
        self.observed = Some((before.st_dev as u64, before.st_ino));
        if before.st_uid != unsafe { libc::geteuid() }
            || before.st_mode & libc::S_IFMT != libc::S_IFDIR
            || before.st_mode & 0o7777 != 0o700
        {
            return Err(refusal(
                "original release tree ownership changed before open",
            ));
        }
        #[cfg(test)]
        checkpoint(Boundary::Observed, &self.path)?;
        // SAFETY: same retained ancestor and fixed leaf, no symlink traversal.
        let fd = unsafe {
            libc::openat(
                self.parent.descriptor().as_raw_fd(),
                leaf.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(persist(std::io::Error::last_os_error()));
        }
        // First action after successful open: install the actual FD in the
        // retained original. All subsequent errors/unwinds leave it there.
        self.root = Some(unsafe { File::from_raw_fd(fd) });
        #[cfg(test)]
        checkpoint(Boundary::Opened, &self.path)?;
        let root = self.root.as_ref().expect("retained tree descriptor");
        let held = root.metadata().map_err(persist)?;
        if !owned(&held, true) || self.observed != Some((held.dev(), held.ino())) {
            return Err(refusal("original release tree changed while opening"));
        }
        self.parent.verify()?;
        #[cfg(test)]
        checkpoint(Boundary::BeforeRootSync, &self.path)?;
        root.sync_all().map_err(persist)?;
        #[cfg(test)]
        checkpoint(Boundary::BeforeParentSync, &self.path)?;
        // SAFETY: descriptor remains owned by the original retained ancestor.
        if unsafe { libc::fsync(self.parent.descriptor().as_raw_fd()) } != 0 {
            return Err(persist(std::io::Error::last_os_error()));
        }
        // Transfer custody before final validation AND before the caller's
        // gate postcheck. No fallible operation separates take and install.
        let path = self.path.clone();
        *tree = Some(PreparedTree {
            path,
            identity: (held.dev(), held.ino()),
            items: BTreeMap::new(),
            aliases: BTreeSet::new(),
            bytes: 0,
            path_bytes: 0,
            partial: None,
            root_stamp: None,
            parent_stamp: None,
            root: self.root.take().expect("retained tree descriptor"),
        });
        #[cfg(test)]
        checkpoint(Boundary::Installed, &self.path)?;
        tree.as_ref()
            .expect("retained completed tree")
            .verify_root(parent)
    }
    #[cfg(test)]
    pub(in crate::release_update) fn held_identity(&self) -> Option<(u64, u64)> {
        self.root.as_ref().map(|file| {
            let m = file.metadata().unwrap();
            (m.dev(), m.ino())
        })
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::release_update) enum Boundary {
    Created,
    Observed,
    Opened,
    BeforeRootSync,
    BeforeParentSync,
    Installed,
}
#[cfg(test)]
type Hook = Box<dyn FnMut(Boundary, &std::path::Path) -> Result<()>>;
#[cfg(test)]
thread_local! { static HOOK: std::cell::RefCell<Option<Hook>> = const { std::cell::RefCell::new(None) }; }
#[cfg(test)]
fn checkpoint(boundary: Boundary, path: &std::path::Path) -> Result<()> {
    HOOK.with_borrow_mut(|hook| match hook.as_mut() {
        Some(hook) => hook(boundary, path),
        None => Ok(()),
    })
}
#[cfg(test)]
pub(in crate::release_update) fn with_hook<T>(
    hook: impl FnMut(Boundary, &std::path::Path) -> Result<()> + 'static,
    f: impl FnOnce() -> T,
) -> T {
    struct Reset(Option<Hook>);
    impl Drop for Reset {
        fn drop(&mut self) {
            let previous = self.0.take();
            HOOK.with_borrow_mut(|h| *h = previous);
        }
    }
    let _reset = Reset(HOOK.with_borrow_mut(|h| h.replace(Box::new(hook))));
    f()
}
#[cfg(test)]
#[path = "bundle_tree_creation_tests.rs"]
mod tests;
