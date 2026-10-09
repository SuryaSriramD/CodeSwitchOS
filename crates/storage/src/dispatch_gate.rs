//! Advisory serialization of durable authority changes and a short transport submission.
//! This coordinates cooperating Store clients; it is not a sandbox for other processes.
use crate::{Error, Result};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, OsStr},
    fs::{self, File, OpenOptions},
    marker::PhantomData,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

const DIRECTORY: &str = ".codeswitch-dispatch";
const WAIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(5);

// Diagnostic state is per calling test thread and never exists in production.
#[cfg(test)]
thread_local! {
    static OPEN_STAGE: std::cell::Cell<&'static str> = const { std::cell::Cell::new("not started") };
}
#[cfg(test)]
pub(crate) fn trace_open(stage: &'static str) {
    OPEN_STAGE.with(|current| current.set(stage));
}
#[cfg(test)]
pub(crate) fn opening_stage() -> &'static str {
    OPEN_STAGE.with(std::cell::Cell::get)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
}
impl Identity {
    fn of(file: &File) -> Result<Self> {
        let m = file.metadata()?;
        Ok(Self {
            device: m.dev(),
            inode: m.ino(),
        })
    }
}

pub(crate) struct DispatchGate {
    database_path: PathBuf,
    database: File,
    database_identity: Identity,
    exclusively_created: bool,
    parent: File,
    parent_identity: Identity,
    directory: File,
    directory_identity: Identity,
    lock_name: CString,
    lock_identity: Identity,
}

/// Private, non-Clone and non-deserializable. The borrow ties this to one exact
/// Store instance. Thread affinity prevents sharing one guard between mutations
/// and a concurrent transport callback. Dropping releases the advisory lock.
/// Never call a normal commit recursively while holding this guard.
pub struct DispatchGuard<'a> {
    gate: &'a DispatchGate,
    lock: File,
    _thread_bound: PhantomData<Rc<()>>,
}

/// Exclusive liveness of one cooperating workspace operation owner. This lock
/// is independent of database writes and supplies no permission or proof that
/// an orphaned external helper/OS operation stopped after its owner died.
pub struct WorkspaceLifecycleGuard<'a> {
    gate: &'a DispatchGate,
    lock: File,
    name: CString,
    identity: Identity,
}

impl WorkspaceLifecycleGuard<'_> {
    pub fn validate(&self) -> Result<()> {
        self.gate.verify()?;
        validate_file(&self.lock, true)?;
        let current = open_at(&self.gate.directory, &self.name, libc::O_RDWR, 0)?;
        validate_file(&current, true)?;
        if Identity::of(&current)? != self.identity || Identity::of(&self.lock)? != self.identity {
            return Err(Error::DispatchIdentityChanged);
        }
        Ok(())
    }
}
impl Drop for WorkspaceLifecycleGuard<'_> {
    fn drop(&mut self) {
        unsafe { libc::flock(self.lock.as_raw_fd(), libc::LOCK_UN) };
    }
}

impl DispatchGate {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        #[cfg(test)]
        trace_open("dispatch open: canonicalize parent");
        let parent_path = fs::canonicalize(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new(".")),
        )?;
        let filename = path.file_name().ok_or(Error::InvalidInput)?;
        let database_path = parent_path.join(filename);
        #[cfg(test)]
        trace_open("dispatch open: parent descriptor");
        let parent = open_dir(&parent_path)?;
        let parent_identity = Identity::of(&parent)?;
        // Create the database leaf before SQLite opens it, retaining a no-follow
        // descriptor so later path substitution or hard-link aliases fail closed.
        let name = cstring(filename)?;
        // Only this successful O_EXCL can supply current-open creation
        // provenance. An existing zero-byte file is deliberately not fresh.
        #[cfg(test)]
        trace_open("dispatch open: exclusive database leaf");
        let (database, exclusively_created) = match open_at(
            &parent,
            &name,
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
            0o600,
        ) {
            Ok(file) => (file, true),
            Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                #[cfg(test)]
                trace_open("dispatch open: existing database leaf");
                (open_at(&parent, &name, libc::O_RDWR, 0)?, false)
            }
            Err(error) => return Err(error),
        };
        #[cfg(test)]
        trace_open("dispatch: validate database");
        validate_file(&database, false)?;
        let database_identity = Identity::of(&database)?;
        let directory_name = CString::new(DIRECTORY).expect("static path");
        #[cfg(test)]
        trace_open("dispatch open: create lock directory");
        let created = unsafe { libc::mkdirat(parent.as_raw_fd(), directory_name.as_ptr(), 0o700) };
        if created != 0
            && std::io::Error::last_os_error().kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(std::io::Error::last_os_error().into());
        }
        #[cfg(test)]
        trace_open("dispatch: open lock directory");
        let directory = open_at(
            &parent,
            &directory_name,
            libc::O_RDONLY | libc::O_DIRECTORY,
            0,
        )?;
        #[cfg(test)]
        trace_open("dispatch: validate lock directory");
        validate_directory(&directory)?;
        let directory_identity = Identity::of(&directory)?;
        let digest = Sha256::digest(
            [
                database_path.as_os_str().as_bytes(),
                &database_identity.device.to_le_bytes(),
                &database_identity.inode.to_le_bytes(),
            ]
            .concat(),
        );
        let lock_name = CString::new(format!("{}.lock", hex::encode(digest))).expect("hex path");
        #[cfg(test)]
        trace_open("dispatch open: create lock leaf");
        let lock = open_or_create_lock(&directory, &lock_name)?;
        #[cfg(test)]
        trace_open("dispatch: validate lock leaf");
        validate_file(&lock, true)?;
        let lock_identity = Identity::of(&lock)?;
        let gate = Self {
            database_path,
            database,
            database_identity,
            exclusively_created,
            parent,
            parent_identity,
            directory,
            directory_identity,
            lock_name,
            lock_identity,
        };
        gate.verify()?;
        Ok(gate)
    }

    pub(crate) fn exclusively_created(&self) -> bool {
        self.exclusively_created
    }

    pub(crate) fn acquire(&self) -> Result<DispatchGuard<'_>> {
        self.acquire_with_timeout(WAIT)
    }

    pub(crate) fn acquire_workspace_lifecycle(
        &self,
        operation_id: &str,
    ) -> Result<WorkspaceLifecycleGuard<'_>> {
        let id = uuid::Uuid::parse_str(operation_id).map_err(|_| Error::InvalidInput)?;
        if id.is_nil() || id.to_string() != operation_id {
            return Err(Error::InvalidInput);
        }
        self.verify()?;
        let name = CString::new(format!(
            "{}.workspace-{id}",
            self.lock_name.to_string_lossy()
        ))
        .map_err(|_| Error::InvalidInput)?;
        let lock = open_or_create_lock(&self.directory, &name)?;
        #[cfg(test)]
        trace_open("dispatch: validate lock leaf");
        validate_file(&lock, true)?;
        let identity = Identity::of(&lock)?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = std::io::Error::last_os_error();
            return Err(if error.kind() == std::io::ErrorKind::WouldBlock {
                Error::DispatchBusy
            } else {
                error.into()
            });
        }
        let guard = WorkspaceLifecycleGuard {
            gate: self,
            lock,
            name,
            identity,
        };
        guard.validate()?;
        Ok(guard)
    }

    fn acquire_with_timeout(&self, timeout: Duration) -> Result<DispatchGuard<'_>> {
        self.verify()?;
        // A fresh descriptor for EVERY acquisition is essential: dup/try_clone
        // shares an open-file description and can defeat same-process exclusion.
        #[cfg(test)]
        trace_open("dispatch: existing lock leaf");
        let lock = open_at(&self.directory, &self.lock_name, libc::O_RDWR, 0)?;
        #[cfg(test)]
        trace_open("dispatch: validate lock leaf");
        validate_file(&lock, true)?;
        if Identity::of(&lock)? != self.lock_identity {
            return Err(Error::DispatchIdentityChanged);
        }
        let deadline = Instant::now() + timeout;
        loop {
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                break;
            }
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::WouldBlock
                && error.kind() != std::io::ErrorKind::Interrupted
            {
                return Err(error.into());
            }
            if Instant::now() >= deadline {
                return Err(Error::DispatchBusy);
            }
            std::thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
        }
        let guard = DispatchGuard {
            gate: self,
            lock,
            _thread_bound: PhantomData,
        };
        self.validate(&guard)?;
        Ok(guard)
    }

    pub(crate) fn validate(&self, guard: &DispatchGuard<'_>) -> Result<()> {
        if !std::ptr::eq(self, guard.gate) || Identity::of(&guard.lock)? != self.lock_identity {
            return Err(Error::DispatchGuardMismatch);
        }
        self.verify()
    }

    /// Original no-follow database identity, usable only beneath this exact
    /// retained guard. The path is a locator; callers also compare its identity.
    pub(crate) fn backup_database_identity(
        &self,
        guard: &DispatchGuard<'_>,
    ) -> Result<(&Path, u64, u64)> {
        self.validate(guard)?;
        Ok((
            &self.database_path,
            self.database_identity.device,
            self.database_identity.inode,
        ))
    }

    pub(crate) fn verify(&self) -> Result<()> {
        #[cfg(test)]
        trace_open("dispatch verify: canonicalize original database and parent");
        if fs::canonicalize(&self.database_path)? != self.database_path
            || Identity::of(&open_dir(
                self.database_path.parent().ok_or(Error::InvalidInput)?,
            )?)? != self.parent_identity
        {
            return Err(Error::DispatchIdentityChanged);
        }
        validate_file(&self.database, false)?;
        #[cfg(test)]
        trace_open("dispatch verify: current database descriptor");
        let database = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(&self.database_path)?;
        #[cfg(test)]
        trace_open("dispatch: validate database");
        validate_file(&database, false)?;
        if Identity::of(&database)? != self.database_identity {
            return Err(Error::DispatchIdentityChanged);
        }
        #[cfg(test)]
        trace_open("dispatch verify: retained lock directory");
        validate_directory(&self.directory)?;
        let directory_name = CString::new(DIRECTORY).expect("static path");
        #[cfg(test)]
        trace_open("dispatch: open lock directory");
        let directory = open_at(
            &self.parent,
            &directory_name,
            libc::O_RDONLY | libc::O_DIRECTORY,
            0,
        )?;
        if Identity::of(&directory)? != self.directory_identity {
            return Err(Error::DispatchIdentityChanged);
        }
        #[cfg(test)]
        trace_open("dispatch: existing lock leaf");
        let lock = open_at(&self.directory, &self.lock_name, libc::O_RDWR, 0)?;
        #[cfg(test)]
        trace_open("dispatch: validate lock leaf");
        validate_file(&lock, true)?;
        if Identity::of(&lock)? != self.lock_identity {
            return Err(Error::DispatchIdentityChanged);
        }
        Ok(())
    }
}
impl Drop for DispatchGuard<'_> {
    fn drop(&mut self) {
        unsafe { libc::flock(self.lock.as_raw_fd(), libc::LOCK_UN) };
    }
}
fn cstring(value: &OsStr) -> Result<CString> {
    CString::new(value.as_bytes()).map_err(|_| Error::InvalidInput)
}
fn open_dir(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(path)?)
}
// Keep creation separate from opening an existing lock. Darwin's combined
// openat(O_CREAT) path has a reported concurrent first-create ENOENT race
// (golang/go#81246). This avoids that path; it is not an errno retry. Only
// EEXIST permits a second, noncreating open through the same retained directory.
// Callers still validate type, ownership, mode, link count and exact identity.
fn open_or_create_lock(parent: &File, name: &CString) -> Result<File> {
    match open_at(
        parent,
        name,
        libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
        0o600,
    ) {
        Ok(file) => Ok(file),
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            open_at(parent, name, libc::O_RDWR, 0)
        }
        Err(error) => Err(error),
    }
}
fn open_at(parent: &File, name: &CString, flags: i32, mode: libc::mode_t) -> Result<File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            libc::c_uint::from(mode),
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn validate_file(file: &File, private: bool) -> Result<()> {
    let m = file.metadata()?;
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != unsafe { libc::geteuid() }
        || (private && m.mode() & 0o777 != 0o600)
    {
        return Err(Error::DispatchIdentityChanged);
    }
    Ok(())
}
fn validate_directory(file: &File) -> Result<()> {
    let m = file.metadata()?;
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o777 != 0o700 {
        return Err(Error::DispatchIdentityChanged);
    }
    Ok(())
}

#[cfg(test)]
#[path = "dispatch_gate_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "workspace_lifecycle_guard_tests.rs"]
mod workspace_lifecycle_guard_tests;
