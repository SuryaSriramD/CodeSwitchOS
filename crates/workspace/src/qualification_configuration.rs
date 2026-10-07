//! One fixed private configuration sibling beneath an already-held parent.
//! This primitive supplies no mount origin, native launch or journal authority.
use super::*;
use std::io::{Seek, SeekFrom};

#[path = "qualification_runtime_observation.rs"]
mod runtime_observation;
pub use runtime_observation::{
    ExperimentConfigurationRuntimeObservation, ExperimentRuntimeNode, ExperimentRuntimeNodeKind,
    EXPERIMENT_RUNTIME_MAX_DECLARED_BYTES, EXPERIMENT_RUNTIME_MAX_DEPTH,
    EXPERIMENT_RUNTIME_MAX_NODES, EXPERIMENT_RUNTIME_MAX_PATH_BYTES,
};

pub const EXPERIMENT_CONFIGURATION_CHILD: &str = "codeswitch-qualification-configuration";
pub const METADATA_CONFIGURATION_CHILD: &str = "codeswitch-metadata-configuration";
pub const EXPERIMENT_CONFIGURATION_MAX_BYTES: usize = 64 * 1024;
const DIRECTORIES: [&str; 4] = ["", "home", "provider-home", "runtime-tmp"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentConfigurationObservation {
    pub version: u32,
    pub parent_identity: QualificationPhysicalIdentity,
    pub nodes: Vec<QualificationFixtureNode>,
    pub configuration_sha256: String,
    pub configuration_bytes: u64,
    pub observation_digest: String,
    pub execution_available: bool,
}

/// Original retained descriptors only. No Deserialize, adoption, retry or cleanup.
/// Construction clones the given descriptor; its path is never reopened as authority.
/// Every obtained child/file descriptor is retained before subsequent validation,
/// writes or sync. A failed mkdir/open may leave a child without a held child FD;
/// the original parent and caller's mount remain the reconciliation anchors.
pub struct HeldExperimentConfiguration {
    parent: Root,
    child: &'static str,
    directories: BTreeMap<&'static str, Root>,
    file: Option<File>,
    attempted: bool,
    expected: Option<Vec<u8>>,
    observed: Option<ExperimentConfigurationObservation>,
}
impl HeldExperimentConfiguration {
    pub fn from_held_parent(parent: &HeldQualificationParent) -> Result<Self> {
        Self::for_child(parent, EXPERIMENT_CONFIGURATION_CHILD)
    }
    fn for_child(parent: &HeldQualificationParent, child: &'static str) -> Result<Self> {
        verify_dir(&parent.root, None)?;
        Ok(Self {
            parent: clone_root(&parent.root)?,
            child,
            directories: BTreeMap::new(),
            file: None,
            attempted: false,
            expected: None,
            observed: None,
        })
    }
    pub fn root_path(&self) -> PathBuf {
        self.parent.path.join(self.child)
    }
    pub fn observation(&self) -> Option<&ExperimentConfigurationObservation> {
        self.observed.as_ref()
    }
    pub fn stage(
        &mut self,
        config: &[u8],
        cancellation: &VolumeCancellation,
    ) -> Result<&ExperimentConfigurationObservation> {
        self.stage_controlled(config, &Control::new(cancellation))
    }
    fn stage_controlled(
        &mut self,
        config: &[u8],
        control: &Control<'_>,
    ) -> Result<&ExperimentConfigurationObservation> {
        if self.attempted {
            return Err(Error::DestinationExists);
        }
        self.attempted = true;
        if config.is_empty() || config.len() > EXPERIMENT_CONFIGURATION_MAX_BYTES {
            return Err(Error::SizeLimit);
        }
        self.expected = Some(config.to_vec());
        control.check("configurationStart")?;
        verify_dir(&self.parent, None)?;
        for name in DIRECTORIES {
            self.create_directory(name, control)?;
        }
        self.create_file(control)?;
        for root in self.directories.values() {
            control.check("configurationSyncDirectory")?;
            verify_dir(root, Some(self.parent.directory.metadata()?.dev()))?;
            root.directory.sync_all()?;
        }
        let observed = self.observe(control)?;
        self.observed = Some(observed);
        self.observed.as_ref().ok_or(Error::Integrity)
    }
    pub fn verify(&self, cancellation: &VolumeCancellation) -> Result<()> {
        let expected = self.observed.as_ref().ok_or(Error::Integrity)?;
        if &self.observe(&Control::new(cancellation))? != expected {
            return Err(Error::SourceChanged);
        }
        Ok(())
    }
    fn create_directory(&mut self, name: &'static str, control: &Control<'_>) -> Result<()> {
        self.verify_retained(control)?;
        let parent = if name.is_empty() {
            &self.parent
        } else {
            self.directories.get("").ok_or(Error::Integrity)?
        };
        let leaf = if name.is_empty() { self.child } else { name };
        let component = component(leaf)?;
        control.check("configurationMkdir")?;
        if unsafe { libc::mkdirat(parent.directory.as_raw_fd(), component.as_ptr(), 0o700) } != 0 {
            let error = std::io::Error::last_os_error();
            return Err(if error.kind() == std::io::ErrorKind::AlreadyExists {
                Error::DestinationExists
            } else {
                error.into()
            });
        }
        let path = parent.path.join(leaf);
        let fd = unsafe {
            libc::openat(
                parent.directory.as_raw_fd(),
                component.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        self.directories.insert(
            name,
            Root {
                path,
                directory: unsafe { File::from_raw_fd(fd) },
            },
        );
        control.check("configurationDirectoryHeld")?;
        self.verify_retained(control)?;
        let parent = if name.is_empty() {
            &self.parent
        } else {
            self.directories.get("").ok_or(Error::Integrity)?
        };
        control.check("configurationSyncParent")?;
        parent.directory.sync_all()?;
        Ok(())
    }
    fn create_file(&mut self, control: &Control<'_>) -> Result<()> {
        self.verify_retained(control)?;
        let parent = self
            .directories
            .get("provider-home")
            .ok_or(Error::Integrity)?;
        control.check("configurationCreateFile")?;
        let fd = unsafe {
            libc::openat(
                parent.directory.as_raw_fd(),
                c"config.toml".as_ptr(),
                libc::O_RDWR
                    | libc::O_CREAT
                    | libc::O_EXCL
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
                0o600,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        self.file = Some(unsafe { File::from_raw_fd(fd) });
        control.check("configurationFileHeld")?;
        control.check("configurationChmodFile")?;
        if unsafe {
            libc::fchmod(
                self.file.as_ref().ok_or(Error::Integrity)?.as_raw_fd(),
                0o600,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        let config = self.expected.as_ref().ok_or(Error::Integrity)?.clone();
        let mut remaining = config.as_slice();
        while !remaining.is_empty() {
            control.check("configurationWriteFile")?;
            self.verify_retained(control)?;
            match self.file.as_mut().ok_or(Error::Integrity)?.write(remaining) {
                Ok(0) => return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into()),
                Ok(n) => remaining = &remaining[n..],
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
        }
        control.check("configurationSyncFile")?;
        self.file.as_ref().ok_or(Error::Integrity)?.sync_all()?;
        self.verify_retained(control)
    }
    fn verify_retained(&self, control: &Control<'_>) -> Result<()> {
        control.check("configurationVerifyAnchors")?;
        verify_dir(&self.parent, None)?;
        let device = self.parent.directory.metadata()?.dev();
        for (name, root) in &self.directories {
            control.check("configurationVerifyDirectory")?;
            verify_dir(root, Some(device))?;
            let parent = if name.is_empty() {
                &self.parent
            } else {
                self.directories.get("").ok_or(Error::Integrity)?
            };
            let leaf = if name.is_empty() { self.child } else { name };
            if root.path != parent.path.join(leaf)
                || !named_identity(parent, leaf, &root.directory.metadata()?)?
            {
                return Err(Error::SourceChanged);
            }
        }
        if let Some(file) = &self.file {
            let parent = self
                .directories
                .get("provider-home")
                .ok_or(Error::Integrity)?;
            let metadata = file.metadata()?;
            if !metadata.is_file()
                || metadata.dev() != device
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.nlink() != 1
                || metadata.mode() & 0o7777 != 0o600
                || !named_identity(parent, "config.toml", &metadata)?
            {
                return Err(Error::SourceChanged);
            }
        }
        Ok(())
    }
    fn observe(&self, control: &Control<'_>) -> Result<ExperimentConfigurationObservation> {
        self.verify_retained(control)?;
        if self.directories.len() != DIRECTORIES.len() {
            return Err(Error::Integrity);
        }
        let initial_stamps = self
            .directories
            .iter()
            .map(|(name, root)| Ok((*name, stamp(&root.directory.metadata()?))))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut nodes = Vec::new();
        for name in DIRECTORIES {
            control.check("configurationObserveDirectory")?;
            let root = self.directories.get(name).ok_or(Error::Integrity)?;
            let expected: Vec<String> = match name {
                "" => vec!["home".into(), "provider-home".into(), "runtime-tmp".into()],
                "provider-home" => vec!["config.toml".into()],
                _ => vec![],
            };
            if names_controlled(root, control)? != expected.into_iter().collect() {
                return Err(Error::SourceChanged);
            }
            nodes.push(QualificationFixtureNode {
                relative_path: name.into(),
                directory: true,
                mode: 0o700,
                identity: QualificationPhysicalIdentity::of(&root.directory.metadata()?),
                size_bytes: None,
                sha256: None,
            });
        }
        let held = self.file.as_ref().ok_or(Error::Integrity)?;
        let before = held.metadata()?;
        let expected = self.expected.as_ref().ok_or(Error::Integrity)?;
        if before.len() != expected.len() as u64 {
            return Err(Error::SourceChanged);
        }
        let mut file = held.try_clone()?;
        control.check("configurationReadFile")?;
        file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::with_capacity(expected.len() + 1);
        file.take(expected.len() as u64 + 1)
            .read_to_end(&mut bytes)?;
        if &bytes != expected || stamp(&before) != stamp(&held.metadata()?) {
            return Err(Error::SourceChanged);
        }
        self.verify_retained(control)?;
        for (name, initial) in initial_stamps {
            control.check("configurationFinalDirectoryStamp")?;
            if stamp(
                &self
                    .directories
                    .get(name)
                    .ok_or(Error::Integrity)?
                    .directory
                    .metadata()?,
            ) != initial
            {
                return Err(Error::SourceChanged);
            }
        }
        let digest = hash(expected);
        nodes.push(QualificationFixtureNode {
            relative_path: "provider-home/config.toml".into(),
            directory: false,
            mode: 0o600,
            identity: QualificationPhysicalIdentity::of(&before),
            size_bytes: Some(before.len()),
            sha256: Some(digest.clone()),
        });
        nodes.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        let mut record = ExperimentConfigurationObservation {
            version: 1,
            parent_identity: QualificationPhysicalIdentity::of(&self.parent.directory.metadata()?),
            nodes,
            configuration_sha256: digest,
            configuration_bytes: expected.len() as u64,
            observation_digest: String::new(),
            execution_available: false,
        };
        record.observation_digest = hash(&serde_json::to_vec(&(
            "experimentConfigurationPhysicalV1",
            &record,
        ))?);
        control.check("configurationComplete")?;
        Ok(record)
    }
}

/// Separately named metadata fixture under an original held parent. This cannot
/// replace or adopt an existing V2 configuration sibling. Like the original
/// primitive, it grants no journal authority, process launch or runtime trust.
/// The caller must retain this object after every partial staging outcome.
pub struct HeldMetadataConfiguration {
    inner: HeldExperimentConfiguration,
}
impl HeldMetadataConfiguration {
    pub fn from_held_parent(parent: &HeldQualificationParent) -> Result<Self> {
        Ok(Self {
            inner: HeldExperimentConfiguration::for_child(parent, METADATA_CONFIGURATION_CHILD)?,
        })
    }
    pub fn root_path(&self) -> PathBuf {
        self.inner.root_path()
    }
    pub fn observation(&self) -> Option<&ExperimentConfigurationObservation> {
        self.inner.observation()
    }
    pub fn stage(
        &mut self,
        config: &[u8],
        cancellation: &VolumeCancellation,
    ) -> Result<&ExperimentConfigurationObservation> {
        self.inner.stage(config, cancellation)
    }
    pub fn verify(&self, cancellation: &VolumeCancellation) -> Result<()> {
        self.inner.verify(cancellation)
    }
    pub fn observe_runtime_state(
        &self,
        options: &crate::VolumeOperationOptions,
    ) -> Result<ExperimentConfigurationRuntimeObservation> {
        self.inner.observe_runtime_state(options)
    }
    /// Duplicate the retained empty synthetic HOME only after strict prelaunch
    /// verification. No path is reopened, and a record cannot supply this FD.
    pub fn synthetic_home_fd(&self, cancellation: &VolumeCancellation) -> Result<File> {
        self.inner.verify(cancellation)?;
        let fd = self
            .inner
            .directories
            .get("home")
            .ok_or(Error::Integrity)?
            .directory
            .try_clone()?;
        self.inner.verify(cancellation)?;
        Ok(fd)
    }
}
fn named_identity(parent: &Root, name: &str, metadata: &Metadata) -> Result<bool> {
    let name = component(name)?;
    let mut current = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.directory.as_raw_fd(),
            name.as_ptr(),
            current.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let current = unsafe { current.assume_init() };
    Ok(current.st_dev as u64 == metadata.dev() && current.st_ino == metadata.ino())
}
#[cfg(test)]
#[path = "qualification_configuration_tests.rs"]
mod tests;
