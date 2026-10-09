//! Retained one-shot snapshot data materialization. This supplies no allocation,
//! execution, adoption, cleanup or quiescence authority.
use super::*;
use crate::{HelperInterruption, VolumeCancellation, VolumeOperationOptions};
use flate2::{write::ZlibEncoder, Compression};
use sha1::Sha1;
use std::{
    ffi::{CStr, CString},
    io::{self, Read},
    os::fd::{AsRawFd, BorrowedFd, FromRawFd},
    os::unix::fs::MetadataExt,
    sync::mpsc,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[path = "snapshot_merged_materialization.rs"]
mod merged;
pub use merged::{
    MergedCheckPhase, MergedSnapshotMaterializationObservation, RetainedMergedSnapshotMaterializer,
};

#[path = "snapshot_dependency_materialization.rs"]
mod dependency;
pub use dependency::RetainedDependencySnapshotMaterializer;

#[path = "snapshot_materialization_gate.rs"]
mod mutation_gate;
pub use mutation_gate::{SnapshotMutationGate, SnapshotMutationGuard, SnapshotMutationKind};

const CHUNK: usize = 64 * 1024;
const MAX_DIRECTORIES: usize = 50_000;
const MAX_PATH_BYTES: u64 = 16 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 32 * 1024 * 1024;
const MIN_RESERVE: u64 = 64 * 1024 * 1024;
const MAX_POLICY: u64 = 4 * 1024 * 1024 * 1024;
const CONFIG: &[u8] = b"[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tfilemode = true\n\tlogallrefupdates = false\n\thooksPath = .git/disabled-hooks\n\tautocrlf = false\n";
const HEAD: &[u8] = b"ref: refs/heads/codeswitch-baseline\n";

/// Conservative application accounting, not a physical disk reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotMaterializationPolicy {
    pub max_charged_bytes: u64,
    pub minimum_available_reserve_bytes: u64,
}
impl Default for SnapshotMaterializationPolicy {
    fn default() -> Self {
        Self {
            max_charged_bytes: 2 * 1024 * 1024 * 1024,
            minimum_available_reserve_bytes: MIN_RESERVE,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotMaterializationIdentity {
    pub device: u64,
    pub inode: u64,
}
impl SnapshotMaterializationIdentity {
    fn of(m: &fs::Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotMaterializationObservation {
    pub repository: ManagedRepository,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub parent_identity: SnapshotMaterializationIdentity,
    pub root_identity: SnapshotMaterializationIdentity,
    pub worktree_files: usize,
    pub directory_count: usize,
    pub file_count: usize,
    pub written_bytes: u64,
    pub estimated_charged_bytes: u64,
    pub charged_bytes: u64,
    pub filesystem_block_bytes: u64,
    pub available_bytes_before: u64,
    pub available_bytes_after: u64,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotMaterializationRetention {
    pub attempted: bool,
    pub mutation_attempted: bool,
    pub root_held: bool,
    pub partial_file_held: bool,
    pub completed: bool,
}

#[derive(Clone)]
struct Control {
    stop: VolumeCancellation,
    secondary_stop: Option<VolumeCancellation>,
    deadline: Instant,
}
impl Control {
    fn new(options: &VolumeOperationOptions) -> Result<Self> {
        let timeout = options.timeout.min(Duration::from_secs(300));
        let this = Self {
            stop: options.cancellation.clone(),
            secondary_stop: None,
            deadline: Instant::now()
                .checked_add(timeout)
                .ok_or(Error::SizeLimit)?,
        };
        this.check()?;
        Ok(this)
    }
    fn check(&self) -> Result<()> {
        if self
            .secondary_stop
            .as_ref()
            .is_some_and(VolumeCancellation::is_cancelled)
        {
            self.stop.cancel();
        }
        if self.stop.is_cancelled() {
            return Err(Error::HelperInterrupted(HelperInterruption::Cancelled));
        }
        if Instant::now() >= self.deadline {
            self.stop.cancel();
            return Err(Error::HelperInterrupted(HelperInterruption::TimedOut));
        }
        #[cfg(test)]
        tests::checkpoint();
        if self.stop.is_cancelled() {
            return Err(Error::HelperInterrupted(HelperInterruption::Cancelled));
        }
        Ok(())
    }
}
// Propagates the same deadline through existing cancellation-aware snapshot
// hashing. Dropping the sender wakes the worker; no UI-thread join occurs.
struct DeadlineWake(Option<mpsc::SyncSender<()>>);
impl DeadlineWake {
    fn start(control: &Control) -> Result<Self> {
        let (send, recv) = mpsc::sync_channel(1);
        let c = control.clone();
        std::thread::Builder::new()
            .name("snapshot-materialization-deadline".into())
            .spawn(move || loop {
                if c.secondary_stop
                    .as_ref()
                    .is_some_and(VolumeCancellation::is_cancelled)
                {
                    c.stop.cancel();
                    break;
                }
                if c.stop.is_cancelled() {
                    break;
                }
                let remaining = c.deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    c.stop.cancel();
                    break;
                }
                let wait = if c.secondary_stop.is_some() {
                    remaining.min(Duration::from_millis(10))
                } else {
                    remaining
                };
                match recv.recv_timeout(wait) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                }
            })?;
        Ok(Self(Some(send)))
    }
}
impl Drop for DeadlineWake {
    fn drop(&mut self) {
        self.0.take();
    }
}

#[derive(Clone)]
struct FileEvidence {
    identity: SnapshotMaterializationIdentity,
    mode: u32,
    length: u64,
    digest: [u8; 32],
}
#[derive(Default)]
struct Accounting {
    charged: u64,
    written: u64,
    block: u64,
    estimate: u64,
    before: u64,
}

/// Original held parent and all partial effects remain owned after failure.
/// There is no constructor from history, Clone, retry, cleanup or FD extraction.
pub struct RetainedSnapshotMaterializer {
    parent: Root,
    child: String,
    policy: SnapshotMaterializationPolicy,
    root: Option<Root>,
    partial_file: Option<File>,
    partial_directory: Option<Root>,
    control: Option<Control>,
    attempted: bool,
    mutation_attempted: bool,
    directories: BTreeMap<String, SnapshotMaterializationIdentity>,
    files: BTreeMap<String, FileEvidence>,
    children: BTreeMap<String, BTreeSet<String>>,
    accounting: Accounting,
    observation: Option<SnapshotMaterializationObservation>,
    merged_observation: Option<MergedSnapshotMaterializationObservation>,
}
impl RetainedSnapshotMaterializer {
    /// Identity-only boundary: the trusted caller separately authenticates and
    /// retains the original volume/allocation and its application lock.
    pub fn from_held_parent(
        path: &Path,
        parent_fd: BorrowedFd<'_>,
        destination_id: Uuid,
        policy: SnapshotMaterializationPolicy,
    ) -> Result<Self> {
        if destination_id.is_nil()
            || policy.max_charged_bytes == 0
            || policy.max_charged_bytes > MAX_POLICY
            || policy.minimum_available_reserve_bytes < MIN_RESERVE
            || policy.minimum_available_reserve_bytes > MAX_POLICY
        {
            return Err(Error::SizeLimit);
        }
        let parent = Root {
            path: path.to_owned(),
            directory: File::from(parent_fd.try_clone_to_owned()?),
        };
        verify_directory(&parent, None)?;
        Ok(Self {
            parent,
            child: format!("validation-{destination_id}"),
            policy,
            root: None,
            partial_file: None,
            partial_directory: None,
            control: None,
            attempted: false,
            mutation_attempted: false,
            directories: BTreeMap::new(),
            files: BTreeMap::new(),
            children: BTreeMap::new(),
            accounting: Accounting::default(),
            observation: None,
            merged_observation: None,
        })
    }
    pub fn observation(&self) -> Option<&SnapshotMaterializationObservation> {
        self.observation.as_ref()
    }
    pub fn retention(&self) -> SnapshotMaterializationRetention {
        SnapshotMaterializationRetention {
            attempted: self.attempted,
            mutation_attempted: self.mutation_attempted,
            root_held: self.root.is_some(),
            partial_file_held: self.partial_file.is_some(),
            completed: self.observation.is_some() || self.merged_observation.is_some(),
        }
    }
    /// Exactly one call may attempt materialization. The caller passes only its
    /// remaining total budget; this primitive cannot extend that deadline.
    pub fn materialize(
        &mut self,
        snapshot: &Snapshot,
        options: &VolumeOperationOptions,
    ) -> Result<&SnapshotMaterializationObservation> {
        self.materialize_inner(snapshot, options, None)
    }
    /// Gate each bounded filesystem mutation with the caller's original native
    /// exclusion. Refusal consumes this attempt and retains partial effects.
    pub fn materialize_with_gate(
        &mut self,
        snapshot: &Snapshot,
        options: &VolumeOperationOptions,
        gate: &dyn SnapshotMutationGate,
    ) -> Result<&SnapshotMaterializationObservation> {
        self.materialize_inner(snapshot, options, Some(gate))
    }
    fn materialize_inner(
        &mut self,
        snapshot: &Snapshot,
        options: &VolumeOperationOptions,
        gate: Option<&dyn SnapshotMutationGate>,
    ) -> Result<&SnapshotMaterializationObservation> {
        if self.attempted {
            return Err(Error::ReconciliationRequired);
        }
        self.attempted = true;
        let control = Control::new(options)?;
        self.control = Some(control.clone());
        let _wake = DeadlineWake::start(&control)?;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run(MaterializationInput::Captured(snapshot), &control, gate)
        }))
        .unwrap_or(Err(Error::Integrity));
        if result.is_err() {
            self.observation = None;
        }
        result?;
        self.observation.as_ref().ok_or(Error::Integrity)
    }
    /// Exact bounded historical-data verification, without reopening ownership.
    /// The original expired deadline/Stop is never reset by this read.
    pub fn verify(&self, snapshot: &Snapshot, options: &VolumeOperationOptions) -> Result<()> {
        let original = self.control.as_ref().ok_or(Error::Integrity)?;
        original.check()?;
        let mut control = Control::new(options)?;
        control.deadline = control.deadline.min(original.deadline);
        // Both tokens must remain clear; the original token stays authoritative.
        control.secondary_stop = Some(options.cancellation.clone());
        control.stop = original.stop.clone();
        control.check()?;
        let _wake = DeadlineWake::start(&control)?;
        let observed = self.observation.as_ref().ok_or(Error::Integrity)?;
        snapshot.validate_with_cancellation(Some(&control.stop))?;
        if snapshot.id != observed.snapshot_id
            || snapshot.capture_digest_cancellable(Some(&control.stop))? != observed.capture_digest
        {
            return Err(Error::Integrity);
        }
        self.verify_tree(&control)?;
        original.check()?;
        if options.cancellation.is_cancelled() {
            return Err(Error::HelperInterrupted(HelperInterruption::Cancelled));
        }
        Ok(())
    }
    fn run(
        &mut self,
        input: MaterializationInput<'_>,
        control: &Control,
        gate: Option<&dyn SnapshotMutationGate>,
    ) -> Result<()> {
        control.check()?;
        input.validate(control)?;
        let snapshot = input.tree()?;
        let maximum = SnapshotLimits::default();
        if snapshot.entries.len() > maximum.max_files
            || snapshot
                .entries
                .iter()
                .any(|e| e.data.len() as u64 > maximum.max_file_bytes)
        {
            return Err(Error::SizeLimit);
        }
        let total = snapshot
            .entries
            .iter()
            .try_fold(0u64, |n, e| add(n, e.data.len() as u64))?;
        if total > maximum.max_total_bytes {
            return Err(Error::SizeLimit);
        }
        self.verify_parent()?;
        let space = available(&self.parent.directory)?;
        let plan = Plan::build(&snapshot, self.parent.path.join(&self.child), control)?;
        self.accounting.block = space.block;
        self.accounting.before = space.bytes;
        self.accounting.estimate = plan.estimate(space.block)?;
        if self.accounting.estimate > self.policy.max_charged_bytes
            || add(
                self.accounting.estimate,
                self.policy.minimum_available_reserve_bytes,
            )? > space.bytes
        {
            return Err(Error::SizeLimit);
        }
        self.children = plan.children.clone();
        self.charge_node(true)?;
        control.check()?;
        {
            let _guard = mutation_gate::enter(gate, SnapshotMutationKind::CreateDirectory)?;
            control.check()?;
            self.mutation_attempted = true; // Even a failed mutation syscall is uncertain.
            mkdir(&self.parent.directory, &self.child)?;
            #[cfg(test)]
            tests::effect("rootCreated")?;
            let root = open_directory_raw(&self.parent, &self.child)?;
            self.root = Some(root); // Retain before chmod/sync/verification can fail.
            #[cfg(test)]
            tests::effect("rootOpened")?;
            chmod(&self.root.as_ref().unwrap().directory, 0o700)?;
            self.parent.directory.sync_all()?;
        }
        self.verify_root()?;
        self.directories.insert(
            String::new(),
            SnapshotMaterializationIdentity::of(&self.root.as_ref().unwrap().directory.metadata()?),
        );
        let mut directories = plan.directories.iter().collect::<Vec<_>>();
        directories.sort_by_key(|p| (p.matches('/').count(), *p));
        for path in directories {
            control.check()?;
            self.verify_root()?;
            let (parent, leaf) = split(path)?;
            let held = self.resolve(parent)?;
            self.charge_node(true)?;
            let _guard = mutation_gate::enter(gate, SnapshotMutationKind::CreateDirectory)?;
            control.check()?;
            mkdir(&held.directory, leaf)?;
            self.partial_directory = Some(open_directory_raw(&held, leaf)?);
            let child = self.partial_directory.as_ref().unwrap();
            chmod(&child.directory, 0o700)?;
            verify_directory(child, Some(self.parent.directory.metadata()?.dev()))?;
            held.directory.sync_all()?;
            self.directories.insert(
                path.clone(),
                SnapshotMaterializationIdentity::of(&child.directory.metadata()?),
            );
            self.partial_directory.take();
        }
        for (i, entry) in snapshot.entries.iter().enumerate() {
            self.write_file(
                &entry.path,
                if entry.executable { 0o700 } else { 0o600 },
                control,
                gate,
                |out| out.bytes(&snapshot.entries[i].data),
            )?;
        }
        for object in plan.objects.values() {
            let path = format!(".git/objects/{}/{}", &object.id[..2], &object.id[2..]);
            let bytes = object.bytes(&snapshot);
            self.write_file(&path, 0o600, control, gate, |out| {
                let mut encoder = ZlibEncoder::new(out, Compression::none());
                write!(encoder, "{} {}\0", object.kind, bytes.len())?;
                for chunk in bytes.chunks(CHUNK) {
                    encoder.write_all(chunk)?;
                }
                encoder.finish()?;
                Ok(())
            })?;
        }
        for (path, bytes) in &plan.metadata {
            self.write_file(path, 0o600, control, gate, |out| out.bytes(bytes))?;
        }
        self.write_file(".git/index", 0o600, control, gate, |out| {
            write_index(&snapshot, &plan.blobs, out)
        })?;
        for path in self.directories.keys() {
            control.check()?;
            let held = self.resolve(path)?;
            let _guard = mutation_gate::enter(gate, SnapshotMutationKind::Synchronize)?;
            control.check()?;
            held.directory.sync_all()?;
        }
        self.verify_tree(control)?;
        let after = available(&self.parent.directory)?.bytes;
        if after < self.policy.minimum_available_reserve_bytes {
            return Err(Error::SizeLimit);
        }
        macro_rules! observation {
            ($kind:ident { $($extra:tt)* }) => {
                $kind {
                    repository: plan.repository,
                    parent_identity: SnapshotMaterializationIdentity::of(&self.parent.directory.metadata()?),
                    root_identity: *self.directories.get("").ok_or(Error::Integrity)?,
                    worktree_files: snapshot.entries.len(),
                    directory_count: self.directories.len(),
                    file_count: self.files.len(),
                    written_bytes: self.accounting.written,
                    estimated_charged_bytes: self.accounting.estimate,
                    charged_bytes: self.accounting.charged,
                    filesystem_block_bytes: self.accounting.block,
                    available_bytes_before: self.accounting.before,
                    available_bytes_after: after,
                    execution_available: false,
                    $($extra)*
                }
            };
        }
        match input {
            MaterializationInput::Captured(original) => {
                let capture_digest = original.capture_digest_cancellable(Some(&control.stop))?;
                control.check()?;
                self.verify_root()?;
                self.observation = Some(observation!(SnapshotMaterializationObservation {
                    snapshot_id: original.id.clone(),
                    capture_digest,
                }));
            }
            MaterializationInput::Merged(merge) => {
                control.check()?;
                self.verify_root()?;
                let candidate = merge.candidate().ok_or(Error::Integrity)?.record().clone();
                self.merged_observation =
                    Some(observation!(MergedSnapshotMaterializationObservation {
                        merge_digest: merge.digest().into(),
                        candidate,
                    }));
            }
        }
        Ok(())
    }
    fn verify_parent(&self) -> Result<()> {
        verify_directory(&self.parent, None)
    }
    fn verify_root(&self) -> Result<()> {
        self.verify_parent()?;
        let root = self.root.as_ref().ok_or(Error::Integrity)?;
        verify_directory(root, Some(self.parent.directory.metadata()?.dev()))?;
        let current = open_directory(
            &self.parent,
            &self.child,
            self.parent.directory.metadata()?.dev(),
        )?;
        if safe_fs::identity(&current.directory.metadata()?)
            != safe_fs::identity(&root.directory.metadata()?)
        {
            return Err(Error::SourceChanged);
        }
        Ok(())
    }
    fn resolve(&self, path: &str) -> Result<Root> {
        self.resolve_with_control(path, self.control.as_ref().ok_or(Error::Integrity)?)
    }
    fn resolve_with_control(&self, path: &str, control: &Control) -> Result<Root> {
        self.verify_root()?;
        let root = self.root.as_ref().ok_or(Error::Integrity)?;
        let mut held = clone_root(root)?;
        let mut prefix = String::new();
        if !path.is_empty() {
            for part in path.split('/') {
                control.check()?;
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(part);
                held = open_directory(&held, part, root.directory.metadata()?.dev())?;
                if self.directories.get(&prefix)
                    != Some(&SnapshotMaterializationIdentity::of(
                        &held.directory.metadata()?,
                    ))
                {
                    return Err(Error::SourceChanged);
                }
            }
        }
        Ok(held)
    }
    fn charge_node(&mut self, directory: bool) -> Result<()> {
        // Two filesystem allocation units per inode/directory for metadata.
        let cost = self
            .accounting
            .block
            .checked_mul(if directory { 3 } else { 2 })
            .ok_or(Error::SizeLimit)?;
        self.accounting.charged = add(self.accounting.charged, cost)?;
        if self.accounting.charged > self.accounting.estimate
            || self.accounting.charged > self.policy.max_charged_bytes
        {
            return Err(Error::SizeLimit);
        }
        ensure_space(
            &self.parent.directory,
            self.policy.minimum_available_reserve_bytes,
            cost,
        )
    }
    fn write_file(
        &mut self,
        path: &str,
        mode: u32,
        control: &Control,
        gate: Option<&dyn SnapshotMutationGate>,
        write: impl FnOnce(&mut Output<'_>) -> io::Result<()>,
    ) -> Result<()> {
        control.check()?;
        let (parent, leaf) = split(path)?;
        let held = self.resolve(parent)?;
        self.charge_node(false)?;
        let name = component(leaf)?;
        {
            let _guard = mutation_gate::enter(gate, SnapshotMutationKind::CreateFile)?;
            control.check()?;
            let fd = unsafe {
                libc::openat(
                    held.directory.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC
                        | libc::O_NONBLOCK,
                    mode,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error().into());
            }
            self.partial_file = Some(unsafe { File::from_raw_fd(fd) });
            #[cfg(test)]
            tests::effect("fileOpened")?;
            chmod(self.partial_file.as_ref().unwrap(), mode)?;
        }
        let (length, digest) = {
            let mut out = Output {
                file: self.partial_file.as_mut().unwrap(),
                control,
                gate,
                failed: false,
                account: &mut self.accounting,
                policy: self.policy,
                size: 0,
                digest: Sha256::new(),
            };
            let result = write(&mut out);
            if let Err(error) = result {
                control.check()?;
                return Err(error.into());
            }
            control.check()?;
            let _guard = mutation_gate::enter(gate, SnapshotMutationKind::Synchronize)?;
            control.check()?;
            out.file.sync_all()?;
            (out.size, out.digest.finalize().into())
        };
        let metadata = self.partial_file.as_ref().unwrap().metadata()?;
        if !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.dev() != held.directory.metadata()?.dev()
            || metadata.len() != length
            || metadata.blocks().checked_mul(512).ok_or(Error::SizeLimit)?
                > add(
                    round(length, self.accounting.block)?,
                    self.accounting
                        .block
                        .checked_mul(2)
                        .ok_or(Error::SizeLimit)?,
                )?
        {
            return Err(Error::Integrity);
        }
        verify_leaf(&held.directory, leaf, &metadata)?;
        self.files.insert(
            path.to_owned(),
            FileEvidence {
                identity: SnapshotMaterializationIdentity::of(&metadata),
                mode,
                length,
                digest,
            },
        );
        {
            let _guard = mutation_gate::enter(gate, SnapshotMutationKind::Synchronize)?;
            control.check()?;
            held.directory.sync_all()?;
        }
        control.check()?;
        self.verify_root()?;
        self.partial_file.take();
        Ok(())
    }
    fn verify_tree(&self, control: &Control) -> Result<()> {
        self.verify_root()?;
        let mut stamps = BTreeMap::new();
        for (path, identity) in &self.directories {
            control.check()?;
            let held = self.resolve_with_control(path, control)?;
            let metadata = held.directory.metadata()?;
            if SnapshotMaterializationIdentity::of(&metadata) != *identity
                || names(
                    &held.directory,
                    control,
                    self.children.get(path).map_or(0, BTreeSet::len),
                )? != self.children.get(path).cloned().unwrap_or_default()
            {
                return Err(Error::Integrity);
            }
            stamps.insert(path.clone(), stamp(&metadata));
        }
        let mut file_stamps = BTreeMap::new();
        for (path, expected) in &self.files {
            control.check()?;
            let (parent, leaf) = split(path)?;
            let held = self.resolve_with_control(parent, control)?;
            let name = component(leaf)?;
            let fd = unsafe {
                libc::openat(
                    held.directory.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error().into());
            }
            let mut file = unsafe { File::from_raw_fd(fd) };
            let before = file.metadata()?;
            if !before.is_file()
                || before.nlink() != 1
                || before.uid() != unsafe { libc::geteuid() }
                || before.mode() & 0o7777 != expected.mode
                || before.len() != expected.length
                || SnapshotMaterializationIdentity::of(&before) != expected.identity
            {
                return Err(Error::Integrity);
            }
            let mut hash = Sha256::new();
            let mut left = expected.length;
            let mut chunk = [0; CHUNK];
            while left > 0 {
                control.check()?;
                let take = left.min(CHUNK as u64) as usize;
                file.read_exact(&mut chunk[..take])?;
                hash.update(&chunk[..take]);
                left -= take as u64;
            }
            if <[u8; 32]>::from(hash.finalize()) != expected.digest
                || stamp(&before) != stamp(&file.metadata()?)
            {
                return Err(Error::SourceChanged);
            }
            verify_leaf(&held.directory, leaf, &before)?;
            file_stamps.insert(path.clone(), stamp(&before));
        }
        for (path, expected) in file_stamps {
            control.check()?;
            let (parent, leaf) = split(&path)?;
            let held = self.resolve_with_control(parent, control)?;
            let name = component(leaf)?;
            let fd = unsafe {
                libc::openat(
                    held.directory.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error().into());
            }
            let file = unsafe { File::from_raw_fd(fd) };
            let metadata = file.metadata()?;
            if stamp(&metadata) != expected {
                return Err(Error::SourceChanged);
            }
            verify_leaf(&held.directory, leaf, &metadata)?;
        }
        for (path, expected) in stamps {
            control.check()?;
            if stamp(
                &self
                    .resolve_with_control(&path, control)?
                    .directory
                    .metadata()?,
            ) != expected
            {
                return Err(Error::SourceChanged);
            }
        }
        control.check()?;
        self.verify_root()
    }
}

struct Output<'a> {
    file: &'a mut File,
    control: &'a Control,
    gate: Option<&'a dyn SnapshotMutationGate>,
    failed: bool,
    account: &'a mut Accounting,
    policy: SnapshotMaterializationPolicy,
    size: u64,
    digest: Sha256,
}
impl Output<'_> {
    fn bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        for chunk in bytes.chunks(CHUNK) {
            self.write_all(chunk)?;
        }
        Ok(())
    }
}
impl Output<'_> {
    fn write_inner(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let checked = || -> Result<(usize, u64, u64)> {
            self.control.check()?;
            let n = bytes.len().min(CHUNK);
            let next = add(self.size, n as u64)?;
            let cost = round(next, self.account.block)?
                .checked_sub(round(self.size, self.account.block)?)
                .ok_or(Error::SizeLimit)?;
            let charged = add(self.account.charged, cost)?;
            if charged > self.account.estimate || charged > self.policy.max_charged_bytes {
                return Err(Error::SizeLimit);
            }
            ensure_space(self.file, self.policy.minimum_available_reserve_bytes, cost)?;
            Ok((n, next, cost))
        };
        let (n, _next, cost) = checked().map_err(io::Error::other)?;
        // Charge before an attempted write; a short/error write never refills it.
        self.account.charged = add(self.account.charged, cost).map_err(io::Error::other)?;
        let _guard = mutation_gate::enter(self.gate, SnapshotMutationKind::WriteChunk)
            .map_err(io::Error::other)?;
        self.control.check().map_err(io::Error::other)?;
        let written = self.file.write(&bytes[..n])?;
        self.size = add(self.size, written as u64).map_err(io::Error::other)?;
        self.account.written =
            add(self.account.written, written as u64).map_err(io::Error::other)?;
        self.digest.update(&bytes[..written]);
        Ok(written)
    }
}
impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.failed {
            return Err(io::Error::other("Original materialization write failed"));
        }
        // Set before all fallible callbacks, including unwind: encoder Drop
        // must not retry IO while a gate/IO panic is still propagating.
        self.failed = true;
        let result = self.write_inner(bytes);
        if result.is_ok() {
            self.failed = false;
        }
        result
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::other("Original materialization write failed"));
        }
        // Mark failed before entering a fallible guard; only complete success
        // reopens this original stream. Encoder Drop cannot retry a refused IO.
        self.failed = true;
        let _guard = mutation_gate::enter(self.gate, SnapshotMutationKind::Flush)
            .map_err(io::Error::other)?;
        self.control.check().map_err(io::Error::other)?;
        self.file.flush()?;
        self.failed = false;
        Ok(())
    }
}

struct Space {
    block: u64,
    bytes: u64,
}
fn available(file: &File) -> Result<Space> {
    #[cfg(test)]
    if let Some((unit, blocks)) = tests::space_override() {
        return space_from_units(unit, unit, blocks);
    }
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::fstatvfs(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let stat = unsafe { stat.assume_init() };
    space_from_units(stat.f_frsize, stat.f_bsize, u64::from(stat.f_bavail))
}
fn space_from_units(unit: u64, _io_hint: u64, available_blocks: u64) -> Result<Space> {
    let block = unit;
    if unit == 0 || !(512..=1_048_576).contains(&block) || !block.is_power_of_two() {
        return Err(Error::Unsupported(
            "unsupported filesystem allocation unit".into(),
        ));
    }
    Ok(Space {
        block,
        bytes: available_blocks.checked_mul(unit).ok_or(Error::SizeLimit)?,
    })
}
fn ensure_space(file: &File, reserve: u64, required: u64) -> Result<()> {
    if available(file)?.bytes < add(reserve, required)? {
        Err(Error::SizeLimit)
    } else {
        Ok(())
    }
}
fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or(Error::SizeLimit)
}
fn round(n: u64, block: u64) -> Result<u64> {
    if n == 0 {
        return Ok(0);
    }
    add(n, block - 1)?
        .checked_div(block)
        .and_then(|v| v.checked_mul(block))
        .ok_or(Error::SizeLimit)
}
fn clone_root(root: &Root) -> Result<Root> {
    Ok(Root {
        path: root.path.clone(),
        directory: root.directory.try_clone()?,
    })
}
fn verify_directory(root: &Root, device: Option<u64>) -> Result<()> {
    root.verify()?;
    let m = root.directory.metadata()?;
    if !root.path.is_absolute()
        || root.path.canonicalize()?.as_os_str() != root.path.as_os_str()
        || !m.is_dir()
        || m.mode() & 0o7777 != 0o700
        || m.uid() != unsafe { libc::geteuid() }
        || device.is_some_and(|d| d != m.dev())
    {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn component(s: &str) -> Result<CString> {
    if s.is_empty() || matches!(s, "." | "..") || s.contains('/') {
        return Err(Error::Integrity);
    }
    CString::new(s).map_err(|_| Error::Integrity)
}
fn split(s: &str) -> Result<(&str, &str)> {
    let pair = s.rsplit_once('/').unwrap_or(("", s));
    component(pair.1)?;
    Ok(pair)
}
fn mkdir(parent: &File, name: &str) -> Result<()> {
    let name = component(name)?;
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        let e = io::Error::last_os_error();
        return Err(if e.kind() == io::ErrorKind::AlreadyExists {
            Error::DestinationExists
        } else {
            e.into()
        });
    }
    Ok(())
}
fn chmod(file: &File, mode: u32) -> Result<()> {
    let mode: libc::mode_t = mode.try_into().map_err(|_| Error::Integrity)?;
    if unsafe { libc::fchmod(file.as_raw_fd(), mode) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn open_directory_raw(parent: &Root, name: &str) -> Result<Root> {
    let c = component(name)?;
    let fd = unsafe {
        libc::openat(
            parent.directory.as_raw_fd(),
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let root = Root {
        path: parent.path.join(name),
        directory: unsafe { File::from_raw_fd(fd) },
    };
    Ok(root)
}
fn open_directory(parent: &Root, name: &str, device: u64) -> Result<Root> {
    let root = open_directory_raw(parent, name)?;
    verify_directory(&root, Some(device))?;
    Ok(root)
}
fn verify_leaf(parent: &File, name: &str, before: &fs::Metadata) -> Result<()> {
    let c = component(name)?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            c.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let stat = unsafe { stat.assume_init() };
    if stat.st_dev as u64 != before.dev() || stat.st_ino != before.ino() || stat.st_nlink != 1 {
        return Err(Error::SourceChanged);
    }
    Ok(())
}
fn stamp(m: &fs::Metadata) -> (u64, u64, u64, u32, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mode(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}
fn names(file: &File, control: &Control, limit: usize) -> Result<BTreeSet<String>> {
    use std::os::fd::IntoRawFd;
    struct Dir(*mut libc::DIR);
    impl Drop for Dir {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            };
        }
    }
    let fd = file.try_clone()?.into_raw_fd();
    let raw = unsafe { libc::fdopendir(fd) };
    if raw.is_null() {
        unsafe {
            libc::close(fd);
        };
        return Err(io::Error::last_os_error().into());
    }
    let dir = Dir(raw);
    unsafe {
        libc::rewinddir(dir.0);
    }
    let mut names = BTreeSet::new();
    loop {
        control.check()?;
        #[cfg(target_os = "macos")]
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(target_os = "linux")]
        unsafe {
            *libc::__errno_location() = 0;
        }
        let e = unsafe { libc::readdir(dir.0) };
        if e.is_null() {
            let error = io::Error::last_os_error();
            if error.raw_os_error().is_some_and(|v| v != 0) {
                return Err(error.into());
            }
            break;
        }
        let name = unsafe { CStr::from_ptr((*e).d_name.as_ptr()) }
            .to_str()
            .map_err(|_| Error::Integrity)?;
        if matches!(name, "." | "..") {
            continue;
        }
        names.insert(name.to_owned());
        if names.len() > limit {
            return Err(Error::Integrity);
        }
    }
    Ok(names)
}

#[derive(Clone, Copy)]
enum MaterializationInput<'a> {
    Captured(&'a Snapshot),
    Merged(&'a SnapshotMerge),
}
struct MaterializationTree<'a> {
    entries: &'a [Entry],
    id: &'a str,
    source_head: Option<&'a String>,
    merge: Option<&'a SnapshotMerge>,
}
impl<'a> MaterializationInput<'a> {
    fn validate(self, control: &Control) -> Result<()> {
        match self {
            Self::Captured(snapshot) => snapshot.validate_with_cancellation(Some(&control.stop)),
            Self::Merged(merge) => {
                control.check()?;
                // Safe Rust callers cannot construct or modify a merge result.
                // Its constructor validated immutable complete inputs and the
                // returned candidate. Conflicts never provide materializable data.
                let candidate = merge.candidate().ok_or(Error::Integrity)?;
                if !merge.record().conflicts.is_empty()
                    || merge.record().candidate.as_ref() != Some(candidate.record())
                {
                    return Err(Error::Integrity);
                }
                control.check()
            }
        }
    }
    fn tree(self) -> Result<MaterializationTree<'a>> {
        Ok(match self {
            Self::Captured(snapshot) => MaterializationTree {
                entries: &snapshot.entries,
                id: &snapshot.id,
                source_head: snapshot.source_head.as_ref(),
                merge: None,
            },
            Self::Merged(merge) => {
                let candidate = merge.candidate().ok_or(Error::Integrity)?;
                MaterializationTree {
                    entries: candidate.materialization_entries(),
                    id: &candidate.record().content_digest,
                    source_head: None,
                    merge: Some(merge),
                }
            }
        })
    }
}

struct GitObject {
    id: String,
    kind: &'static str,
    content: Content,
}
enum Content {
    Entry(usize),
    Bytes(Vec<u8>),
}
impl GitObject {
    fn bytes<'a>(&'a self, snapshot: &'a MaterializationTree<'_>) -> &'a [u8] {
        match &self.content {
            Content::Entry(i) => &snapshot.entries[*i].data,
            Content::Bytes(b) => b,
        }
    }
}
struct Plan {
    directories: BTreeSet<String>,
    children: BTreeMap<String, BTreeSet<String>>,
    objects: BTreeMap<String, GitObject>,
    blobs: Vec<[u8; 20]>,
    metadata: BTreeMap<String, Vec<u8>>,
    repository: ManagedRepository,
    index_size: u64,
    work_sizes: Vec<u64>,
    directory_path_bytes: u64,
}
impl Plan {
    fn build(snapshot: &MaterializationTree<'_>, root: PathBuf, control: &Control) -> Result<Self> {
        let mut plan = Self {
            directories: BTreeSet::new(),
            children: BTreeMap::new(),
            objects: BTreeMap::new(),
            blobs: Vec::new(),
            metadata: BTreeMap::new(),
            repository: ManagedRepository {
                root,
                snapshot_id: snapshot.id.to_owned(),
                baseline_commit: String::new(),
                baseline_tree: String::new(),
                source_head: snapshot.source_head.cloned(),
            },
            index_size: 32,
            work_sizes: Vec::new(),
            directory_path_bytes: 0,
        };
        let mut trees: BTreeMap<String, BTreeMap<String, (String, [u8; 20])>> =
            BTreeMap::from([(String::new(), BTreeMap::new())]);
        let mut path_bytes = 0u64;
        for (i, entry) in snapshot.entries.iter().enumerate() {
            control.check()?;
            path_bytes = add(path_bytes, entry.path.len() as u64)?;
            if path_bytes > MAX_PATH_BYTES {
                return Err(Error::SizeLimit);
            }
            plan.add_file(&entry.path)?;
            let oid = plan.object("blob", Content::Entry(i), snapshot, control)?;
            plan.blobs.push(oid);
            plan.work_sizes.push(entry.data.len() as u64);
            let (parent, name) = split(&entry.path)?;
            trees.entry(parent.into()).or_default().insert(
                name.into(),
                (
                    if entry.executable { "100755" } else { "100644" }.into(),
                    oid,
                ),
            );
            let mut p = parent;
            while !p.is_empty() {
                trees.entry(p.into()).or_default();
                p = split(p)?.0;
            }
            plan.index_size = add(
                plan.index_size,
                round(add(63, entry.path.len() as u64)?, 8)?,
            )?;
        }
        if plan.index_size > MAX_METADATA_BYTES {
            return Err(Error::SizeLimit);
        }
        let mut paths = trees.keys().cloned().collect::<Vec<_>>();
        paths.sort_by_key(|p| {
            (
                std::cmp::Reverse(p.split('/').count()),
                std::cmp::Reverse(p.clone()),
            )
        });
        // Root sorts last even for a single-component directory.
        paths.retain(|p| !p.is_empty());
        paths.push(String::new());
        let mut tree_bytes = 0u64;
        for path in paths {
            control.check()?;
            let entries = trees.remove(&path).ok_or(Error::Integrity)?;
            let mut bytes = Vec::new();
            for (name, (mode, oid)) in entries {
                control.check()?;
                let name = name.strip_suffix('/').unwrap_or(&name);
                bytes.extend_from_slice(format!("{mode} {name}\0").as_bytes());
                bytes.extend(oid);
            }
            tree_bytes = add(tree_bytes, bytes.len() as u64)?;
            if tree_bytes > MAX_METADATA_BYTES {
                return Err(Error::SizeLimit);
            }
            let oid = plan.object("tree", Content::Bytes(bytes), snapshot, control)?;
            if path.is_empty() {
                plan.repository.baseline_tree = hex::encode(oid);
            } else {
                let (parent, name) = split(&path)?;
                trees
                    .entry(parent.into())
                    .or_default()
                    .insert(format!("{name}/"), ("40000".into(), oid));
            }
        }
        let commit=format!("tree {}\nauthor CodeSwitchOS Snapshot <snapshot@codeswitch.invalid> 0 +0000\ncommitter CodeSwitchOS Snapshot <snapshot@codeswitch.invalid> 0 +0000\n\nCodeSwitchOS baseline {}\n",plan.repository.baseline_tree,snapshot.id);
        plan.repository.baseline_commit = hex::encode(plan.object(
            "commit",
            Content::Bytes(commit.into_bytes()),
            snapshot,
            control,
        )?);
        plan.metadata.insert(".git/config".into(), CONFIG.to_vec());
        plan.metadata.insert(".git/HEAD".into(), HEAD.to_vec());
        plan.metadata.insert(
            ".git/refs/heads/codeswitch-baseline".into(),
            format!("{}\n", plan.repository.baseline_commit).into_bytes(),
        );
        if let Some(merge) = snapshot.merge {
            let metadata = serde_json::to_vec(&(
                "codeswitchMergedBaselineV1",
                merge.digest(),
                merge.record(),
            ))?;
            if metadata.len() as u64 > MAX_METADATA_BYTES {
                return Err(Error::SizeLimit);
            }
            plan.metadata
                .insert(".git/codeswitch-merge.json".into(), metadata);
        }
        let manifest = serde_json::to_vec(&plan.repository)?;
        if manifest.len() > 64 * 1024 {
            return Err(Error::SizeLimit);
        }
        plan.metadata
            .insert(".git/codeswitch-baseline.json".into(), manifest);
        let files = plan
            .metadata
            .keys()
            .cloned()
            .chain(
                plan.objects
                    .keys()
                    .map(|id| format!(".git/objects/{}/{}", &id[..2], &id[2..])),
            )
            .chain(std::iter::once(".git/index".into()))
            .collect::<Vec<_>>();
        for file in files {
            plan.add_file(&file)?;
        }
        plan.add_directory(".git/disabled-hooks")?;
        Ok(plan)
    }
    fn add_directory(&mut self, path: &str) -> Result<()> {
        if path.is_empty() {
            return Ok(());
        }
        let mut p = path;
        while !p.is_empty() {
            let (parent, name) = split(p)?;
            self.children
                .entry(parent.into())
                .or_default()
                .insert(name.into());
            self.children.entry(p.into()).or_default();
            if self.directories.insert(p.into()) {
                self.directory_path_bytes = add(self.directory_path_bytes, p.len() as u64)?;
                if self.directory_path_bytes > MAX_PATH_BYTES {
                    return Err(Error::SizeLimit);
                }
            }
            if self.directories.len() > MAX_DIRECTORIES {
                return Err(Error::SizeLimit);
            }
            p = parent;
        }
        Ok(())
    }
    fn add_file(&mut self, path: &str) -> Result<()> {
        let (parent, name) = split(path)?;
        self.children
            .entry(parent.into())
            .or_default()
            .insert(name.into());
        self.add_directory(parent)
    }
    fn object(
        &mut self,
        kind: &'static str,
        content: Content,
        snapshot: &MaterializationTree<'_>,
        control: &Control,
    ) -> Result<[u8; 20]> {
        let bytes = match &content {
            Content::Entry(i) => &snapshot.entries[*i].data,
            Content::Bytes(b) => b,
        };
        let mut hash = Sha1::new();
        hash.update(format!("{kind} {}\0", bytes.len()));
        for chunk in bytes.chunks(CHUNK) {
            control.check()?;
            hash.update(chunk);
        }
        let oid: [u8; 20] = hash.finalize().into();
        let id = hex::encode(oid);
        if let Some(old) = self.objects.get(&id) {
            if old.kind != kind || old.bytes(snapshot) != bytes {
                return Err(Error::Integrity);
            }
        } else {
            self.objects
                .insert(id.clone(), GitObject { id, kind, content });
        }
        Ok(oid)
    }
    fn estimate(&self, block: u64) -> Result<u64> {
        let directories = add(self.directories.len() as u64, 1)?;
        let mut cost = directories
            .checked_mul(block.checked_mul(3).ok_or(Error::SizeLimit)?)
            .ok_or(Error::SizeLimit)?;
        let mut file = |bytes: u64| -> Result<()> {
            cost = add(
                cost,
                add(
                    round(bytes, block)?,
                    block.checked_mul(2).ok_or(Error::SizeLimit)?,
                )?,
            )?;
            Ok(())
        };
        for n in &self.work_sizes {
            file(*n)?;
        }
        // Bound zlib storage pessimistically: twice raw bytes plus 1 KiB per object.
        for object in self.objects.values() {
            let n = match &object.content {
                Content::Entry(i) => self.work_sizes[*i],
                Content::Bytes(b) => b.len() as u64,
            };
            file(add(n.checked_mul(2).ok_or(Error::SizeLimit)?, 1024)?)?;
        }
        for bytes in self.metadata.values() {
            file(bytes.len() as u64)?;
        }
        file(self.index_size)?;
        Ok(cost)
    }
}
fn write_index(
    snapshot: &MaterializationTree<'_>,
    blobs: &[[u8; 20]],
    out: &mut Output<'_>,
) -> io::Result<()> {
    struct Index<'a, 'b> {
        out: &'a mut Output<'b>,
        hash: Sha1,
    }
    impl Index<'_, '_> {
        fn bytes(&mut self, b: &[u8]) -> io::Result<()> {
            self.hash.update(b);
            self.out.bytes(b)
        }
    }
    let mut index = Index {
        out,
        hash: Sha1::new(),
    };
    index.bytes(b"DIRC")?;
    index.bytes(&2u32.to_be_bytes())?;
    index.bytes(&(snapshot.entries.len() as u32).to_be_bytes())?;
    for (entry, oid) in snapshot.entries.iter().zip(blobs) {
        let fields: [u32; 10] = [
            0,
            0,
            0,
            0,
            0,
            0,
            if entry.executable { 0o100755 } else { 0o100644 },
            0,
            0,
            entry.data.len() as u32,
        ];
        for n in fields {
            index.bytes(&n.to_be_bytes())?;
        }
        index.bytes(oid)?;
        index.bytes(&(entry.path.len().min(0xfff) as u16).to_be_bytes())?;
        index.bytes(entry.path.as_bytes())?;
        index.bytes(&[0])?;
        let length = 63 + entry.path.len();
        let padding = (8 - length % 8) % 8;
        index.bytes(&[0; 8][..padding])?;
    }
    let digest = index.hash.finalize();
    index.out.bytes(&digest)
}

#[cfg(test)]
#[path = "snapshot_materialization_tests.rs"]
mod tests;
