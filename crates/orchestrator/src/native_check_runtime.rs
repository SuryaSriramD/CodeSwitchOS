//! Direct local checks, never provider inference. There is deliberately no
//! production constructor for qualification until actual OS/toolchain evidence
//! exists. Test qualification cannot be deserialized or enrolled by the UI.
use crate::{
    integration_checks::CheckResourcePolicy, project_checks::CheckDefinition, Error, Result,
};
use codeswitch_runner::{RunnerClient, RunnerCommand, RunnerLaunch};
use codeswitch_workspace::VolumeCancellation;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    os::{
        fd::BorrowedFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone)]
struct FileSeal {
    path: PathBuf,
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    mode: u32,
    links: u64,
    hash: String,
}
impl FileSeal {
    fn matches(&self, m: &fs::Metadata) -> bool {
        m.is_file()
            && (
                m.dev(),
                m.ino(),
                m.len(),
                (m.mtime(), m.mtime_nsec()),
                (m.ctime(), m.ctime_nsec()),
                m.mode(),
                m.nlink(),
            ) == (
                self.device,
                self.inode,
                self.length,
                self.modified,
                self.changed,
                self.mode,
                self.links,
            )
    }
    fn verify(&self, stop: &VolumeCancellation) -> Result<()> {
        if stop.is_cancelled()
            || self.path.canonicalize().map_err(error)? != self.path
            || !self.matches(&fs::symlink_metadata(&self.path).map_err(error)?)
        {
            return Err(unavailable());
        }
        Ok(())
    }
    fn verify_bytes(&self, stop: &VolumeCancellation) -> Result<()> {
        // Synthetic evidence must still describe actual measured bytes. This
        // bounded FD observation is not an atomic executable/loader seal.
        const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
        if self.length > MAX_FILE_BYTES
            || stop.is_cancelled()
            || self.path.canonicalize().map_err(error)? != self.path
        {
            return Err(unavailable());
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&self.path)
            .map_err(error)?;
        if !self.matches(&file.metadata().map_err(error)?) {
            return Err(unavailable());
        }
        let mut h = Sha256::new();
        let mut length = 0u64;
        let mut bytes = [0u8; 64 * 1024];
        loop {
            if stop.is_cancelled() || Instant::now() >= deadline {
                return Err(unavailable());
            }
            let count = file.read(&mut bytes).map_err(error)?;
            if count == 0 {
                break;
            }
            length = length
                .checked_add(count as u64)
                .filter(|n| *n <= self.length)
                .ok_or_else(unavailable)?;
            h.update(&bytes[..count]);
        }
        if stop.is_cancelled()
            || Instant::now() >= deadline
            || length != self.length
            || format!("{:x}", h.finalize()) != self.hash
            || !self.matches(&file.metadata().map_err(error)?)
            || !self.matches(&fs::symlink_metadata(&self.path).map_err(error)?)
            || self.path.canonicalize().map_err(error)? != self.path
        {
            return Err(unavailable());
        }
        Ok(())
    }
    #[cfg(test)]
    fn fixture(path: &Path) -> Self {
        let path = path.canonicalize().unwrap();
        let m = fs::metadata(&path).unwrap();
        Self {
            hash: hash(&fs::read(&path).unwrap()),
            path,
            device: m.dev(),
            inode: m.ino(),
            length: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
            mode: m.mode(),
            links: m.nlink(),
        }
    }
}
/// Sealed current evidence binding, not an approved command definition. No
/// Clone/Deserialize/public data constructor or renderer registration path.
pub struct QualifiedCheckRuntime {
    pub(crate) id: Uuid,
    pub(crate) digest: String,
    pub(crate) policy: CheckResourcePolicy,
    helper: FileSeal,
    programs: BTreeMap<String, FileSeal>,
    environment: BTreeMap<String, String>,
    expires: Instant,
    revoked: Arc<AtomicBool>,
    pub(crate) synthetic: bool,
}
impl QualifiedCheckRuntime {
    pub fn production_unavailable_reason() -> &'static str {
        "Native local-check containment, toolchain, resource and descendant-lifecycle qualification is unavailable"
    }
    pub fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }
    pub(crate) fn verify(&self, stop: &VolumeCancellation) -> Result<()> {
        if stop.is_cancelled()
            || self.revoked.load(Ordering::Acquire)
            || Instant::now() >= self.expires
        {
            return Err(unavailable());
        }
        if !self.synthetic {
            return Err(unavailable());
        } // No real producer exists yet.
        #[cfg(not(test))]
        {
            Err(unavailable())
        }
        #[cfg(test)]
        {
            self.helper.verify(stop)?;
            for file in self.programs.values() {
                file.verify(stop)?;
            }
            Ok(())
        }
    }
    pub(crate) fn verify_bytes(&self, stop: &VolumeCancellation) -> Result<()> {
        self.verify(stop)?;
        self.helper.verify_bytes(stop)?;
        for program in self.programs.values() {
            program.verify_bytes(stop)?;
        }
        self.verify(stop)
    }
    pub(crate) fn resolve(
        &self,
        definition: &CheckDefinition,
        cwd: &Path,
        stop: &VolumeCancellation,
    ) -> Result<(RunnerCommand, String, String)> {
        self.verify(stop)?;
        let program = self
            .programs
            .get(&definition.program)
            .ok_or_else(unavailable)?;
        program.verify(stop)?;
        let mut environment = BTreeMap::new();
        for name in &definition.required_environment_names {
            environment.insert(
                name.clone(),
                self.environment.get(name).ok_or_else(unavailable)?.clone(),
            );
        }
        let env_hash = hash(&serde_json::to_vec(&environment).map_err(error)?);
        Ok((
            RunnerCommand {
                program: program.path.clone(),
                arguments: definition.args.clone(),
                working_directory: cwd.to_owned(),
                environment,
            },
            program.hash.clone(),
            env_hash,
        ))
    }
    pub(crate) fn launch(
        &self,
        launch: RunnerLaunch,
        cwd: BorrowedFd<'_>,
        stop: &VolumeCancellation,
    ) -> Result<RunnerClient> {
        self.verify_bytes(stop)?;
        if stop.is_cancelled() {
            return Err(unavailable());
        }
        RunnerClient::launch_anchored(&self.helper.path, launch, cwd).map_err(error)
    }
    #[cfg(test)]
    pub(crate) fn fixture(
        helper: &Path,
        programs: &[&Path],
        environment: BTreeMap<String, String>,
    ) -> Self {
        let helper = FileSeal::fixture(helper);
        let programs: BTreeMap<_, _> = programs
            .iter()
            .map(|p| (p.to_string_lossy().into_owned(), FileSeal::fixture(p)))
            .collect();
        let digest = hash(
            &serde_json::to_vec(&(
                helper.hash.clone(),
                programs
                    .iter()
                    .map(|(p, s)| (p, &s.hash))
                    .collect::<Vec<_>>(),
                &environment,
            ))
            .unwrap(),
        );
        Self {
            id: Uuid::new_v4(),
            digest,
            policy: CheckResourcePolicy {
                revision: 1,
                max_active_batches: 1,
                admission_timeout_ms: 30_000,
                max_batch_runtime_ms: 3_630_000,
                max_capture_bytes: 64 * 1024,
                minimum_available_bytes: 64 * 1024 * 1024,
            },
            helper,
            programs,
            environment,
            expires: Instant::now() + Duration::from_secs(3930),
            revoked: Arc::new(AtomicBool::new(false)),
            synthetic: true,
        }
    }
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn unavailable() -> Error {
    Error::Permission(QualifiedCheckRuntime::production_unavailable_reason().into())
}
fn error(_: impl std::fmt::Display) -> Error {
    unavailable()
}
