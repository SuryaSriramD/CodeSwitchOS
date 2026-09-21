//! Bounded metadata observations through the original held configuration.
//! Generated contents are never read. These records carry no execution authority.
use super::*;
use crate::VolumeOperationOptions;
use std::{
    os::unix::fs::FileExt,
    time::{Duration, Instant},
};

pub const EXPERIMENT_RUNTIME_MAX_NODES: usize = 256;
pub const EXPERIMENT_RUNTIME_MAX_DEPTH: usize = 16;
pub const EXPERIMENT_RUNTIME_MAX_PATH_BYTES: usize = 64 * 1024;
pub const EXPERIMENT_RUNTIME_MAX_DECLARED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DURATION: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentRuntimeNodeKind {
    Directory,
    RegularFile,
}

/// Metadata only, not a content fingerprint. Paths are literal UTF-8 names
/// relative to the configuration root, with no control characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentRuntimeNode {
    pub relative_path: String,
    pub kind: ExperimentRuntimeNodeKind,
    pub identity: QualificationPhysicalIdentity,
    pub mode: u32,
    pub owner_uid: u32,
    pub link_count: u64,
    pub size_bytes: u64,
    pub modified_at_seconds: i64,
    pub modified_at_nanoseconds: i64,
    pub changed_at_seconds: i64,
    pub changed_at_nanoseconds: i64,
}

/// Serializable observations never reconstruct the original held object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentConfigurationRuntimeObservation {
    pub version: u32,
    pub baseline_observation_digest: String,
    pub parent_identity: QualificationPhysicalIdentity,
    /// The original five nodes, whose identities/modes/config bytes were checked.
    pub fixed_nodes: Vec<QualificationFixtureNode>,
    pub configuration_sha256: String,
    pub configuration_bytes: u64,
    pub generated_nodes: Vec<ExperimentRuntimeNode>,
    pub generated_directory_count: usize,
    pub generated_file_count: usize,
    pub generated_path_bytes: usize,
    pub generated_declared_file_bytes: u64,
    pub observation_digest: String,
    pub metadata_coverage_complete: bool,
    pub generated_contents_observed: bool,
    pub execution_available: bool,
    pub quiescence_verified: bool,
}

struct ObservationControl<'a> {
    stop: &'a VolumeCancellation,
    deadline: Instant,
    #[cfg(test)]
    hook: Option<&'a dyn Fn(&'static str)>,
}
impl<'a> ObservationControl<'a> {
    fn new(options: &'a VolumeOperationOptions) -> Self {
        Self {
            stop: &options.cancellation,
            deadline: Instant::now() + options.timeout.min(MAX_DURATION),
            #[cfg(test)]
            hook: None,
        }
    }
    fn check(&self, _stage: &'static str) -> Result<()> {
        #[cfg(test)]
        if let Some(hook) = self.hook {
            hook(_stage);
        }
        if self.stop.is_cancelled() {
            return Err(Error::HelperInterrupted(HelperInterruption::Cancelled));
        }
        if Instant::now() >= self.deadline {
            self.stop.cancel();
            return Err(Error::HelperInterrupted(HelperInterruption::TimedOut));
        }
        Ok(())
    }
}

impl HeldExperimentConfiguration {
    /// Rechecks the original fixed identities and exact config bytes. Changes
    /// to directory timestamps from new descendants are allowed. The caller
    /// supplies its original sticky Stop and remaining absolute time budget.
    pub fn verify_fixed_configuration(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.verify_fixed_controlled(&ObservationControl::new(options))
    }

    /// Two bounded metadata passes, never generated file contents. Unsupported
    /// or incomplete reads return an error without a partial success record;
    /// the original held descriptors remain owned by `self` on every outcome.
    pub fn observe_runtime_state(
        &self,
        options: &VolumeOperationOptions,
    ) -> Result<ExperimentConfigurationRuntimeObservation> {
        self.observe_runtime_controlled(&ObservationControl::new(options))
    }

    fn verify_fixed_controlled(&self, control: &ObservationControl<'_>) -> Result<()> {
        control.check("runtimeFixedStart")?;
        let baseline = self.observed.as_ref().ok_or(Error::Integrity)?;
        let expected = self.expected.as_ref().ok_or(Error::Integrity)?;
        if self.directories.len() != 4
            || baseline.nodes.len() != 5
            || expected.is_empty()
            || expected.len() > EXPERIMENT_CONFIGURATION_MAX_BYTES
            || baseline.configuration_bytes != expected.len() as u64
            || baseline.configuration_sha256 != hash(expected)
        {
            return Err(Error::Integrity);
        }
        self.verify_retained(&Control::new(control.stop))?;
        if QualificationPhysicalIdentity::of(&self.parent.directory.metadata()?)
            != baseline.parent_identity
        {
            return Err(Error::SourceChanged);
        }
        for name in DIRECTORIES {
            control.check("runtimeFixedAnchor")?;
            let root = self.directories.get(name).ok_or(Error::Integrity)?;
            let prior = baseline
                .nodes
                .iter()
                .find(|n| n.relative_path == name)
                .ok_or(Error::Integrity)?;
            if !prior.directory
                || prior.mode != 0o700
                || QualificationPhysicalIdentity::of(&root.directory.metadata()?) != prior.identity
            {
                return Err(Error::SourceChanged);
            }
        }
        let root = &self.directories.get("").ok_or(Error::Integrity)?.directory;
        if directory_names(root, 3, control)? != ["home", "provider-home", "runtime-tmp"] {
            return Err(Error::SourceChanged);
        }
        // fstatat on a case-insensitive filesystem alone cannot authenticate
        // the literal spelling of the original config filename.
        let provider = &self
            .directories
            .get("provider-home")
            .ok_or(Error::Integrity)?
            .directory;
        let names = directory_names(provider, EXPERIMENT_RUNTIME_MAX_NODES + 1, control)?;
        if !names.iter().any(|n| n == "config.toml")
            || names
                .iter()
                .any(|n| n != "config.toml" && n.eq_ignore_ascii_case("config.toml"))
        {
            return Err(Error::SourceChanged);
        }
        let file = self.file.as_ref().ok_or(Error::Integrity)?;
        let prior = baseline
            .nodes
            .iter()
            .find(|n| n.relative_path == "provider-home/config.toml")
            .ok_or(Error::Integrity)?;
        let before = file.metadata()?;
        if prior.directory
            || prior.mode != 0o600
            || QualificationPhysicalIdentity::of(&before) != prior.identity
            || before.len() != expected.len() as u64
        {
            return Err(Error::SourceChanged);
        }
        let mut offset = 0;
        let mut buffer = [0u8; 4096];
        while offset < expected.len() {
            control.check("runtimeFixedRead")?;
            let cap = buffer.len().min(expected.len() - offset);
            let count = match file.read_at(&mut buffer[..cap], offset as u64) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                other => other?,
            };
            if count == 0 || buffer[..count] != expected[offset..offset + count] {
                return Err(Error::SourceChanged);
            }
            offset += count;
        }
        control.check("runtimeFixedReadComplete")?;
        if stamp(&before) != stamp(&file.metadata()?) {
            return Err(Error::SourceChanged);
        }
        self.verify_retained(&Control::new(control.stop))?;
        if directory_names(root, 3, control)? != ["home", "provider-home", "runtime-tmp"] {
            return Err(Error::SourceChanged);
        }
        control.check("runtimeFixedComplete")
    }

    fn observe_runtime_controlled(
        &self,
        control: &ObservationControl<'_>,
    ) -> Result<ExperimentConfigurationRuntimeObservation> {
        self.verify_fixed_controlled(control)?;
        let first = self.runtime_pass(control)?;
        control.check("runtimeBetweenPasses")?;
        self.verify_fixed_controlled(control)?;
        let second = self.runtime_pass(control)?;
        if first != second {
            return Err(Error::SourceChanged);
        }
        self.verify_fixed_controlled(control)?;
        // Catch changes between the second traversal and the last config read.
        if second.anchors != self.runtime_anchor_stamps(control)? {
            return Err(Error::SourceChanged);
        }
        let baseline = self.observed.as_ref().ok_or(Error::Integrity)?;
        let mut observed = ExperimentConfigurationRuntimeObservation {
            version: 1,
            baseline_observation_digest: baseline.observation_digest.clone(),
            parent_identity: baseline.parent_identity,
            fixed_nodes: baseline.nodes.clone(),
            configuration_sha256: baseline.configuration_sha256.clone(),
            configuration_bytes: baseline.configuration_bytes,
            generated_directory_count: first
                .nodes
                .iter()
                .filter(|n| n.kind == ExperimentRuntimeNodeKind::Directory)
                .count(),
            generated_file_count: first
                .nodes
                .iter()
                .filter(|n| n.kind == ExperimentRuntimeNodeKind::RegularFile)
                .count(),
            generated_path_bytes: first.path_bytes,
            generated_declared_file_bytes: first.declared_bytes,
            generated_nodes: first.nodes,
            observation_digest: String::new(),
            metadata_coverage_complete: true,
            generated_contents_observed: false,
            execution_available: false,
            quiescence_verified: false,
        };
        observed.observation_digest = hash(&serde_json::to_vec(&(
            "experimentConfigurationRuntimeObservationV1",
            &observed,
        ))?);
        control.check("runtimeObservationComplete")?;
        Ok(observed)
    }

    fn runtime_anchor_stamps(&self, control: &ObservationControl<'_>) -> Result<Vec<NodeStamp>> {
        let mut stamps = vec![NodeStamp::of(&self.parent.directory.metadata()?)];
        for name in DIRECTORIES {
            control.check("runtimeAnchorStamp")?;
            stamps.push(NodeStamp::of(
                &self
                    .directories
                    .get(name)
                    .ok_or(Error::Integrity)?
                    .directory
                    .metadata()?,
            ));
        }
        Ok(stamps)
    }

    fn runtime_pass(&self, control: &ObservationControl<'_>) -> Result<RuntimePass> {
        let mut pass = RuntimePass {
            anchors: self.runtime_anchor_stamps(control)?,
            ..RuntimePass::default()
        };
        let device = pass.anchors[0].identity.device;
        for name in ["home", "provider-home", "runtime-tmp"] {
            control.check("runtimePassRoot")?;
            let root = self.directories.get(name).ok_or(Error::Integrity)?;
            pass.walk(&root.directory, name, 0, device, control)?;
        }
        if pass.anchors != self.runtime_anchor_stamps(control)? {
            return Err(Error::SourceChanged);
        }
        pass.nodes
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(pass)
    }
}

#[derive(Default, PartialEq, Eq)]
struct RuntimePass {
    anchors: Vec<NodeStamp>,
    nodes: Vec<ExperimentRuntimeNode>,
    path_bytes: usize,
    declared_bytes: u64,
}
impl RuntimePass {
    fn walk(
        &mut self,
        directory: &File,
        prefix: &str,
        depth: usize,
        device: u64,
        control: &ObservationControl<'_>,
    ) -> Result<()> {
        control.check("runtimeDirectoryStart")?;
        let before = NodeStamp::of(&directory.metadata()?);
        let names = directory_names(directory, EXPERIMENT_RUNTIME_MAX_NODES + 1, control)?;
        for name in &names {
            control.check("runtimeNode")?;
            if prefix == "provider-home" && name == "config.toml" {
                continue;
            }
            let path = format!("{prefix}/{name}");
            let current = metadata_at(directory, name)?;
            let kind = current.generated_kind(device)?;
            self.account(path.len(), depth + 1, kind, current.size)?;
            self.nodes.push(current.node(path.clone(), kind));
            if kind == ExperimentRuntimeNodeKind::Directory {
                control.check("runtimeOpenDirectory")?;
                let child = open_directory(directory, name)?;
                if NodeStamp::of(&child.metadata()?) != current {
                    return Err(Error::SourceChanged);
                }
                self.walk(&child, &path, depth + 1, device, control)?;
                if NodeStamp::of(&child.metadata()?) != current {
                    return Err(Error::SourceChanged);
                }
            }
            control.check("runtimeNodeRecheck")?;
            if metadata_at(directory, name)? != current {
                return Err(Error::SourceChanged);
            }
        }
        if before != NodeStamp::of(&directory.metadata()?)
            || names != directory_names(directory, EXPERIMENT_RUNTIME_MAX_NODES + 1, control)?
        {
            return Err(Error::SourceChanged);
        }
        Ok(())
    }
    fn account(
        &mut self,
        path_bytes: usize,
        depth: usize,
        kind: ExperimentRuntimeNodeKind,
        size: u64,
    ) -> Result<()> {
        if self.nodes.len() >= EXPERIMENT_RUNTIME_MAX_NODES || depth > EXPERIMENT_RUNTIME_MAX_DEPTH
        {
            return Err(Error::SizeLimit);
        }
        self.path_bytes = self
            .path_bytes
            .checked_add(path_bytes)
            .ok_or(Error::SizeLimit)?;
        if kind == ExperimentRuntimeNodeKind::RegularFile {
            self.declared_bytes = self
                .declared_bytes
                .checked_add(size)
                .ok_or(Error::SizeLimit)?;
        }
        if self.path_bytes > EXPERIMENT_RUNTIME_MAX_PATH_BYTES
            || self.declared_bytes > EXPERIMENT_RUNTIME_MAX_DECLARED_BYTES
        {
            return Err(Error::SizeLimit);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NodeStamp {
    identity: QualificationPhysicalIdentity,
    mode: u32,
    uid: u32,
    links: u64,
    size: u64,
    modified: i64,
    modified_ns: i64,
    changed: i64,
    changed_ns: i64,
}
impl NodeStamp {
    fn of(m: &Metadata) -> Self {
        Self {
            identity: QualificationPhysicalIdentity::of(m),
            mode: m.mode(),
            uid: m.uid(),
            links: m.nlink(),
            size: m.len(),
            modified: m.mtime(),
            modified_ns: m.mtime_nsec(),
            changed: m.ctime(),
            changed_ns: m.ctime_nsec(),
        }
    }
    fn generated_kind(&self, device: u64) -> Result<ExperimentRuntimeNodeKind> {
        let kind = match self.mode & libc::S_IFMT as u32 {
            m if m == libc::S_IFDIR as u32 => ExperimentRuntimeNodeKind::Directory,
            m if m == libc::S_IFREG as u32 => ExperimentRuntimeNodeKind::RegularFile,
            _ => return Err(unsupported()),
        };
        // Ordinary permission bits (including 0644/0755) and directory sticky
        // bits are observed, not equated with containment. Original 0700
        // ancestors remain mandatory. Set-id and hardlinked files are outside
        // this narrow metadata policy; no generated node is opened for execution.
        if self.identity.device != device
            || self.uid != unsafe { libc::geteuid() }
            || self.links == 0
            || self.mode & 0o6000 != 0
            || (kind == ExperimentRuntimeNodeKind::RegularFile
                && (self.links != 1 || self.mode & 0o1000 != 0))
        {
            return Err(unsupported());
        }
        Ok(kind)
    }
    fn node(
        &self,
        relative_path: String,
        kind: ExperimentRuntimeNodeKind,
    ) -> ExperimentRuntimeNode {
        ExperimentRuntimeNode {
            relative_path,
            kind,
            identity: self.identity,
            mode: self.mode & 0o7777,
            owner_uid: self.uid,
            link_count: self.links,
            size_bytes: self.size,
            modified_at_seconds: self.modified,
            modified_at_nanoseconds: self.modified_ns,
            changed_at_seconds: self.changed,
            changed_at_nanoseconds: self.changed_ns,
        }
    }
}
fn unsupported() -> Error {
    Error::Unsupported("runtime configuration metadata layout".into())
}
fn runtime_component(name: &str) -> Result<CString> {
    if name.is_empty()
        || matches!(name, "." | "..")
        || name.contains('/')
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c as u32, 0x202a..=0x202e | 0x2066..=0x2069))
    {
        return Err(unsupported());
    }
    CString::new(name).map_err(|_| unsupported())
}
fn runtime_name(name: &CStr) -> Result<&str> {
    let name = name.to_str().map_err(|_| unsupported())?;
    runtime_component(name)?;
    Ok(name)
}
fn open_directory(parent: &File, name: &str) -> Result<File> {
    let name = CString::new(name).map_err(|_| unsupported())?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn metadata_at(parent: &File, name: &str) -> Result<NodeStamp> {
    let name = runtime_component(name)?;
    let mut v = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            v.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let v = unsafe { v.assume_init() };
    Ok(NodeStamp {
        identity: QualificationPhysicalIdentity {
            device: v.st_dev as u64,
            inode: v.st_ino,
        },
        mode: v.st_mode as u32,
        uid: v.st_uid,
        links: v.st_nlink as u64,
        size: u64::try_from(v.st_size).map_err(|_| unsupported())?,
        modified: v.st_mtime,
        modified_ns: v.st_mtime_nsec,
        changed: v.st_ctime,
        changed_ns: v.st_ctime_nsec,
    })
}
fn directory_names(
    directory: &File,
    limit: usize,
    control: &ObservationControl<'_>,
) -> Result<Vec<String>> {
    control.check("runtimeNamesStart")?;
    use std::os::fd::IntoRawFd;
    let fd = open_directory(directory, ".")?.into_raw_fd();
    let raw = unsafe { libc::fdopendir(fd) };
    if raw.is_null() {
        let error = std::io::Error::last_os_error();
        unsafe {
            libc::close(fd);
        }
        return Err(error.into());
    }
    struct Directory(*mut libc::DIR);
    impl Drop for Directory {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    let stream = Directory(raw);
    let mut names = BTreeSet::new();
    loop {
        control.check("runtimeNamesEntry")?;
        #[cfg(target_os = "macos")]
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(target_os = "linux")]
        unsafe {
            *libc::__errno_location() = 0;
        }
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error().is_some_and(|code| code != 0) {
                return Err(error.into());
            }
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let name = runtime_name(name)?;
        if names.len() >= limit {
            return Err(Error::SizeLimit);
        }
        if !names.insert(name.to_owned()) {
            return Err(Error::SourceChanged);
        }
    }
    Ok(names.into_iter().collect())
}

#[cfg(test)]
#[path = "qualification_runtime_observation_tests.rs"]
mod tests;
