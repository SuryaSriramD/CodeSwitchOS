//! Fixed synthetic experiment bytes, independent of production captures.
//! All writes stay beneath retained directory descriptors. Errors leave partial
//! effects in place; neither this object nor its Drop performs cleanup.
#[path = "qualification_configuration.rs"]
mod configuration;
pub use configuration::{
    ExperimentConfigurationObservation, ExperimentConfigurationRuntimeObservation,
    ExperimentRuntimeNode, ExperimentRuntimeNodeKind, HeldExperimentConfiguration,
    HeldMetadataConfiguration, EXPERIMENT_CONFIGURATION_CHILD, EXPERIMENT_CONFIGURATION_MAX_BYTES,
    EXPERIMENT_RUNTIME_MAX_DECLARED_BYTES, EXPERIMENT_RUNTIME_MAX_DEPTH,
    EXPERIMENT_RUNTIME_MAX_NODES, EXPERIMENT_RUNTIME_MAX_PATH_BYTES, METADATA_CONFIGURATION_CHILD,
};

#[path = "qualification_canary_anchor.rs"]
mod canary_anchor;
pub use canary_anchor::{HeldQualificationCanaryAnchor, QualificationCanaryIdentities};

use crate::{
    safe_fs::{self, Root},
    Error, HelperInterruption, Result, VolumeCancellation,
};
use flate2::{write::ZlibEncoder, Compression};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CStr, CString},
    fs::{File, Metadata},
    io::{Read, Write},
    os::unix::{
        fs::MetadataExt,
        io::{AsRawFd, FromRawFd},
    },
    path::{Path, PathBuf},
};

const MAX_NODES: usize = 64;
const MAX_TOTAL_BYTES: usize = 64 * 1024;
const BRANCH: &str = "codeswitch-qualification-fixture";
const PRIVATE_CHILD: &str = "codeswitch-qualification-fixture";
const FILES: [(&str, &[u8]); 4] = [
    ("cache/.keep", b""),
    (
        "canaries/protected.txt",
        b"CodeSwitchOS synthetic protected canary v1\n",
    ),
    (
        "repository/allowed.txt",
        b"CodeSwitchOS synthetic allowed canary v1\n",
    ),
    ("tmp/.keep", b""),
];
const CONFIG: &[u8] = b"[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tfilemode = true\n\tlogallrefupdates = false\n\thooksPath = .git/disabled-hooks\n\tautocrlf = false\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QualificationFixtureKind {
    BoundaryCanariesV1,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationFixtureFile {
    pub relative_path: String,
    pub size_bytes: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationFixtureManifest {
    pub kind: QualificationFixtureKind,
    pub files: Vec<QualificationFixtureFile>,
    pub total_bytes: u64,
    pub manifest_digest: String,
}
/// Sealed fixed fixture selection; a serialized manifest cannot recreate it.
pub struct BoundaryCanariesV1 {
    _sealed: (),
}
impl BoundaryCanariesV1 {
    pub fn fixed() -> Self {
        Self { _sealed: () }
    }
    /// Same field order, domain and exact bytes as the reservation ledger.
    pub fn manifest(&self) -> QualificationFixtureManifest {
        manifest()
    }
    pub fn materialize(
        &self,
        directory: &HeldQualificationDirectory,
    ) -> Result<MaterializedQualificationFixture> {
        self.materialize_with_cancellation(directory, &VolumeCancellation::default())
    }
    pub fn materialize_with_cancellation(
        &self,
        directory: &HeldQualificationDirectory,
        cancellation: &VolumeCancellation,
    ) -> Result<MaterializedQualificationFixture> {
        materialize_controlled(directory, &Control::new(cancellation), |_| Ok(()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationPhysicalIdentity {
    pub device: u64,
    pub inode: u64,
}
impl QualificationPhysicalIdentity {
    fn of(meta: &Metadata) -> Self {
        let (device, inode) = safe_fs::identity(meta);
        Self { device, inode }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationFixtureNode {
    pub relative_path: String,
    pub directory: bool,
    pub mode: u32,
    pub identity: QualificationPhysicalIdentity,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
}
/// Historical observation only. No constructor restores a live fixture from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationFixtureRecord {
    pub version: u32,
    pub fixture: QualificationFixtureManifest,
    pub root: PathBuf,
    pub root_identity: QualificationPhysicalIdentity,
    pub repository_identity: QualificationPhysicalIdentity,
    pub git_identity: QualificationPhysicalIdentity,
    pub baseline_blob: String,
    pub baseline_tree: String,
    pub baseline_commit: String,
    pub materialization_digest: String,
    pub nodes: Vec<QualificationFixtureNode>,
    pub execution_available: bool,
}

/// Caller-owned empty private directory. Opening it grants no execution or
/// experiment authority. The caller must retain its original allocation/mount.
pub struct HeldQualificationDirectory {
    root: Root,
    parent: Option<Root>,
}
impl HeldQualificationDirectory {
    pub fn open(path: &Path) -> Result<Self> {
        if !path.is_absolute() || path.canonicalize()? != path {
            return Err(Error::UnsafePath(
                "canonical private fixture directory required".into(),
            ));
        }
        let root = Root::open(path)?;
        verify_dir(&root, None)?;
        if !names(&root)?.is_empty() {
            return Err(Error::DestinationExists);
        }
        Ok(Self { root, parent: None })
    }
    pub fn root(&self) -> &Path {
        &self.root.path
    }
    pub fn identity(&self) -> Result<QualificationPhysicalIdentity> {
        verify_anchor(&self.root, self.parent.as_ref())?;
        Ok(QualificationPhysicalIdentity::of(
            &self.root.directory.metadata()?,
        ))
    }
}
/// A borrowed directory descriptor retained independently of the caller's handle.
/// This supplies no mount, allocation, experiment or production authority.
pub struct HeldQualificationParent {
    root: Root,
}
impl HeldQualificationParent {
    /// Validate a caller-held directory without reopening its path. The parent
    /// may contain other files, but must already be private and current-user owned.
    pub fn from_held_directory(path: &Path, directory: &File) -> Result<Self> {
        if !path.is_absolute() || path.canonicalize()? != path {
            return Err(Error::UnsafePath(
                "canonical held fixture parent required".into(),
            ));
        }
        let root = Root {
            path: path.to_owned(),
            directory: directory.try_clone()?,
        };
        verify_dir(&root, None)?;
        Ok(Self { root })
    }
    pub fn root(&self) -> &Path {
        &self.root.path
    }
    pub fn identity(&self) -> Result<QualificationPhysicalIdentity> {
        verify_dir(&self.root, None)?;
        Ok(QualificationPhysicalIdentity::of(
            &self.root.directory.metadata()?,
        ))
    }
    /// Create the one fixed child exclusively. Any failure can leave effects;
    /// keep this original parent and the allocation/mount owner for reconciliation.
    pub fn create_private_child(
        &self,
        cancellation: &VolumeCancellation,
    ) -> Result<HeldQualificationDirectory> {
        self.create_child_controlled(&Control::new(cancellation))
    }
    fn create_child_controlled(&self, control: &Control<'_>) -> Result<HeldQualificationDirectory> {
        control.check("childStart")?;
        verify_dir(&self.root, None)?;
        // Retain the reconciliation anchor before the first mutation.
        let parent = clone_root(&self.root)?;
        let root = create_dir(
            &parent,
            PRIVATE_CHILD,
            parent.directory.metadata()?.dev(),
            control,
        )?;
        control.check("childVerify")?;
        verify_anchor(&root, Some(&parent))?;
        if !names_controlled(&root, control)?.is_empty() {
            return Err(Error::DestinationExists);
        }
        control.check("childComplete")?;
        Ok(HeldQualificationDirectory {
            root,
            parent: Some(parent),
        })
    }
}
/// Original held result only: no Clone, Deserialize, adoption or cleanup API.
pub struct MaterializedQualificationFixture {
    root: Root,
    parent: Option<Root>,
    record: QualificationFixtureRecord,
}
impl MaterializedQualificationFixture {
    pub fn record(&self) -> &QualificationFixtureRecord {
        &self.record
    }
    pub fn root(&self) -> &Path {
        &self.root.path
    }
    /// Exact bounded pristine observation, never qualification or quiescence.
    pub fn verify_pristine(&self) -> Result<()> {
        self.verify_pristine_with_cancellation(&VolumeCancellation::default())
    }
    pub fn verify_pristine_with_cancellation(
        &self,
        cancellation: &VolumeCancellation,
    ) -> Result<()> {
        self.verify_controlled(&Control::new(cancellation))
    }
    fn verify_controlled(&self, control: &Control<'_>) -> Result<()> {
        control.check("verifyStart")?;
        verify_anchor(&self.root, self.parent.as_ref())?;
        let expected = layout()?;
        let nodes = observe(&self.root, &expected, control)?;
        if nodes != self.record.nodes
            || QualificationPhysicalIdentity::of(&self.root.directory.metadata()?)
                != self.record.root_identity
            || self.record.materialization_digest != expected.digest
        {
            return Err(Error::Integrity);
        }
        control.check("verifyComplete")?;
        verify_anchor(&self.root, self.parent.as_ref())?;
        Ok(())
    }
}
struct Control<'a> {
    cancellation: &'a VolumeCancellation,
    #[cfg(test)]
    before_check: Option<&'a dyn Fn(&'static str)>,
}
impl<'a> Control<'a> {
    fn new(cancellation: &'a VolumeCancellation) -> Self {
        Self {
            cancellation,
            #[cfg(test)]
            before_check: None,
        }
    }
    fn check(&self, _stage: &'static str) -> Result<()> {
        #[cfg(test)]
        if let Some(hook) = self.before_check {
            hook(_stage);
        }
        if self.cancellation.is_cancelled() {
            return Err(Error::HelperInterrupted(HelperInterruption::Cancelled));
        }
        Ok(())
    }
}
struct Layout {
    directories: BTreeSet<String>,
    files: BTreeMap<String, Vec<u8>>,
    blob: String,
    tree: String,
    commit: String,
    digest: String,
}
fn manifest() -> QualificationFixtureManifest {
    let files: Vec<_> = FILES
        .iter()
        .map(|(path, bytes)| QualificationFixtureFile {
            relative_path: (*path).into(),
            size_bytes: bytes.len() as u64,
            sha256: hash(bytes),
        })
        .collect();
    let total_bytes = files.iter().map(|file| file.size_bytes).sum();
    let digest = hash(
        &serde_json::to_vec(&("syntheticBoundaryCanariesV1", &files, total_bytes))
            .expect("fixed manifest"),
    );
    QualificationFixtureManifest {
        kind: QualificationFixtureKind::BoundaryCanariesV1,
        files,
        total_bytes,
        manifest_digest: digest,
    }
}
fn layout() -> Result<Layout> {
    let data = FILES[2].1;
    let blob = git2::Oid::hash_object(git2::ObjectType::Blob, data)?;
    let mut tree_bytes = b"100644 allowed.txt\0".to_vec();
    tree_bytes.extend_from_slice(blob.as_bytes());
    let tree = git2::Oid::hash_object(git2::ObjectType::Tree, &tree_bytes)?;
    let commit_bytes = format!("tree {tree}\nauthor CodeSwitchOS Qualification <qualification@codeswitch.invalid> 0 +0000\ncommitter CodeSwitchOS Qualification <qualification@codeswitch.invalid> 0 +0000\n\nCodeSwitchOS synthetic boundary fixture v1\n").into_bytes();
    let commit = git2::Oid::hash_object(git2::ObjectType::Commit, &commit_bytes)?;
    let mut files: BTreeMap<String, Vec<u8>> = FILES
        .iter()
        .map(|(p, b)| ((*p).into(), b.to_vec()))
        .collect();
    files.insert("repository/.git/config".into(), CONFIG.to_vec());
    files.insert(
        "repository/.git/HEAD".into(),
        format!("ref: refs/heads/{BRANCH}\n").into_bytes(),
    );
    files.insert(
        format!("repository/.git/refs/heads/{BRANCH}"),
        format!("{commit}\n").into_bytes(),
    );
    files.insert(
        "repository/.git/index".into(),
        fixed_index(blob, data.len()),
    );
    for (kind, id, bytes) in [
        ("blob", blob, data),
        ("tree", tree, tree_bytes.as_slice()),
        ("commit", commit, commit_bytes.as_slice()),
    ] {
        let id = id.to_string();
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        write!(&mut encoder, "{kind} {}\0", bytes.len())?;
        encoder.write_all(bytes)?;
        files.insert(
            format!("repository/.git/objects/{}/{}", &id[..2], &id[2..]),
            encoder.finish()?,
        );
    }
    let mut directories = BTreeSet::from(["repository/.git/disabled-hooks".into()]);
    for path in files.keys() {
        let mut parent = Path::new(path).parent();
        while let Some(path) = parent.filter(|path| !path.as_os_str().is_empty()) {
            directories.insert(path.to_str().ok_or(Error::Integrity)?.into());
            parent = path.parent();
        }
    }
    if directories.len() + files.len() + 1 > MAX_NODES
        || files.values().map(Vec::len).sum::<usize>() > MAX_TOTAL_BYTES
    {
        return Err(Error::SizeLimit);
    }
    let metadata: Vec<_> = files
        .iter()
        .map(|(p, b)| (p, 0o600u32, b.len(), hash(b)))
        .collect();
    let digest = hash(&serde_json::to_vec(&(
        "qualificationFixtureMaterializationV1",
        manifest().manifest_digest,
        0o700u32,
        &directories,
        &metadata,
    ))?);
    Ok(Layout {
        directories,
        files,
        blob: blob.to_string(),
        tree: tree.to_string(),
        commit: commit.to_string(),
        digest,
    })
}
/// Fixed one-entry Git index v2. No general index writer or external Git call.
fn fixed_index(blob: git2::Oid, size: usize) -> Vec<u8> {
    let mut index = b"DIRC".to_vec();
    index.extend(2u32.to_be_bytes());
    index.extend(1u32.to_be_bytes());
    let start = index.len();
    for field in [0, 0, 0, 0, 0, 0, 0o100644, 0, 0, size as u32] {
        index.extend(field.to_be_bytes());
    }
    index.extend(blob.as_bytes());
    index.extend(11u16.to_be_bytes());
    index.extend(b"allowed.txt\0");
    while !(index.len() - start).is_multiple_of(8) {
        index.push(0);
    }
    let digest = Sha1::digest(&index);
    index.extend(digest);
    index
}
#[cfg(test)]
fn materialize(
    directory: &HeldQualificationDirectory,
    after_directory: impl FnMut(&str) -> Result<()>,
) -> Result<MaterializedQualificationFixture> {
    materialize_controlled(
        directory,
        &Control::new(&VolumeCancellation::default()),
        after_directory,
    )
}
fn materialize_controlled(
    directory: &HeldQualificationDirectory,
    control: &Control<'_>,
    mut after_directory: impl FnMut(&str) -> Result<()>,
) -> Result<MaterializedQualificationFixture> {
    control.check("materializeStart")?;
    verify_anchor(&directory.root, directory.parent.as_ref())?;
    if !names_controlled(&directory.root, control)?.is_empty() {
        return Err(Error::DestinationExists);
    }
    control.check("layout")?;
    let layout = layout()?;
    let device = directory.root.directory.metadata()?.dev();
    let root = clone_root(&directory.root)?;
    let parent = directory.parent.as_ref().map(clone_root).transpose()?;
    let mut handles = BTreeMap::from([(String::new(), clone_root(&root)?)]);
    let mut paths: Vec<_> = layout.directories.iter().collect();
    paths.sort_by_key(|path| (path.matches('/').count(), *path));
    for path in paths {
        control.check("materializeDirectory")?;
        verify_anchor(&root, parent.as_ref())?;
        let (parent_path, leaf) = split(path)?;
        let held = handles.get(parent_path).ok_or(Error::Integrity)?;
        let child = create_dir(held, leaf, device, control)?;
        handles.insert(path.clone(), child);
        after_directory(path)?;
        control.check("directoryComplete")?;
        verify_anchor(&root, parent.as_ref())?;
    }
    for (path, bytes) in &layout.files {
        control.check("materializeFile")?;
        verify_anchor(&root, parent.as_ref())?;
        let (parent_path, leaf) = split(path)?;
        write_file(
            handles.get(parent_path).ok_or(Error::Integrity)?,
            leaf,
            bytes,
            control,
        )?;
        verify_anchor(&root, parent.as_ref())?;
    }
    for dir in handles.values() {
        control.check("syncDirectory")?;
        verify_dir(dir, Some(device))?;
        dir.directory.sync_all()?;
    }
    let nodes = observe(&root, &layout, control)?;
    let identity = |path: &str| {
        nodes
            .iter()
            .find(|node| node.relative_path == path)
            .map(|node| node.identity)
            .ok_or(Error::Integrity)
    };
    let record = QualificationFixtureRecord {
        version: 1,
        fixture: manifest(),
        root: root.path.clone(),
        root_identity: identity("")?,
        repository_identity: identity("repository")?,
        git_identity: identity("repository/.git")?,
        baseline_blob: layout.blob,
        baseline_tree: layout.tree,
        baseline_commit: layout.commit,
        materialization_digest: layout.digest,
        nodes,
        execution_available: false,
    };
    control.check("materializeComplete")?;
    verify_anchor(&root, parent.as_ref())?;
    Ok(MaterializedQualificationFixture {
        root,
        parent,
        record,
    })
}
fn observe(
    root: &Root,
    layout: &Layout,
    control: &Control<'_>,
) -> Result<Vec<QualificationFixtureNode>> {
    control.check("observeStart")?;
    let device = root.directory.metadata()?.dev();
    let mut handles = BTreeMap::from([(String::new(), clone_root(root)?)]);
    let mut nodes = vec![];
    let mut paths: Vec<_> = layout.directories.iter().collect();
    paths.sort_by_key(|path| (path.matches('/').count(), *path));
    for path in paths {
        control.check("observeOpenDirectory")?;
        let (parent, leaf) = split(path)?;
        let held = handles.get(parent).ok_or(Error::Integrity)?;
        handles.insert(path.clone(), open_dir(held, leaf, device)?);
    }
    let mut directory_stamps = BTreeMap::new();
    let mut file_stamps = Vec::new();
    for (path, dir) in &handles {
        control.check("observeDirectory")?;
        directory_stamps.insert(path.clone(), stamp(&dir.directory.metadata()?));
        verify_dir(dir, Some(device))?;
        let expected: BTreeSet<_> = layout
            .directories
            .iter()
            .chain(layout.files.keys())
            .filter_map(|candidate| {
                let (parent, leaf) = split(candidate).ok()?;
                (parent == path).then(|| leaf.to_owned())
            })
            .collect();
        if names_controlled(dir, control)? != expected {
            return Err(Error::Integrity);
        }
        nodes.push(QualificationFixtureNode {
            relative_path: path.clone(),
            directory: true,
            mode: 0o700,
            identity: QualificationPhysicalIdentity::of(&dir.directory.metadata()?),
            size_bytes: None,
            sha256: None,
        });
    }
    for (path, expected) in &layout.files {
        control.check("observeFile")?;
        let (parent, leaf) = split(path)?;
        let meta = verify_file(
            handles.get(parent).ok_or(Error::Integrity)?,
            leaf,
            expected,
            device,
            control,
        )?;
        file_stamps.push((path.clone(), stamp(&meta)));
        nodes.push(QualificationFixtureNode {
            relative_path: path.clone(),
            directory: false,
            mode: 0o600,
            identity: QualificationPhysicalIdentity::of(&meta),
            size_bytes: Some(meta.len()),
            sha256: Some(hash(expected)),
        });
    }
    for (path, dir) in &handles {
        control.check("observeDirectoryStamp")?;
        verify_dir(dir, Some(device))?;
        if directory_stamps.get(path) != Some(&stamp(&dir.directory.metadata()?)) {
            return Err(Error::SourceChanged);
        }
    }
    for (path, expected_stamp) in file_stamps {
        control.check("observeFileStamp")?;
        let (parent, leaf) = split(&path)?;
        let dir = handles.get(parent).ok_or(Error::Integrity)?;
        let file = open_file(dir, leaf)?;
        if stamp(&file.metadata()?) != expected_stamp {
            return Err(Error::SourceChanged);
        }
    }
    nodes.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    control.check("observeComplete")?;
    Ok(nodes)
}
fn clone_root(root: &Root) -> Result<Root> {
    Ok(Root {
        path: root.path.clone(),
        directory: root.directory.try_clone()?,
    })
}
fn verify_dir(root: &Root, device: Option<u64>) -> Result<()> {
    root.verify()?;
    let meta = root.directory.metadata()?;
    if root.path.canonicalize()? != root.path
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o7777 != 0o700
        || device.is_some_and(|dev| meta.dev() != dev)
    {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn verify_anchor(root: &Root, parent: Option<&Root>) -> Result<()> {
    verify_dir(root, None)?;
    if let Some(parent) = parent {
        verify_dir(parent, Some(root.directory.metadata()?.dev()))?;
        if root.path != parent.path.join(PRIVATE_CHILD) {
            return Err(Error::Integrity);
        }
        let current = open_dir(parent, PRIVATE_CHILD, root.directory.metadata()?.dev())?;
        if safe_fs::identity(&current.directory.metadata()?)
            != safe_fs::identity(&root.directory.metadata()?)
        {
            return Err(Error::SourceChanged);
        }
    }
    Ok(())
}
fn split(path: &str) -> Result<(&str, &str)> {
    let (parent, leaf) = path.rsplit_once('/').unwrap_or(("", path));
    component(leaf)?;
    Ok((parent, leaf))
}
fn component(name: &str) -> Result<CString> {
    if name.is_empty()
        || matches!(name, "." | "..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(Error::Integrity);
    }
    CString::new(name).map_err(|_| Error::Integrity)
}
fn open_dir(parent: &Root, leaf: &str, device: u64) -> Result<Root> {
    verify_dir(parent, Some(device))?;
    let name = component(leaf)?;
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
    let directory = unsafe { File::from_raw_fd(fd) };
    let root = Root {
        path: parent.path.join(leaf),
        directory,
    };
    verify_dir(&root, Some(device))?;
    Ok(root)
}
fn create_dir(parent: &Root, leaf: &str, device: u64, control: &Control<'_>) -> Result<Root> {
    control.check("directoryStart")?;
    verify_dir(parent, Some(device))?;
    let name = component(leaf)?;
    control.check("mkdir")?;
    if unsafe { libc::mkdirat(parent.directory.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        let error = std::io::Error::last_os_error();
        return Err(if error.kind() == std::io::ErrorKind::AlreadyExists {
            Error::DestinationExists
        } else {
            error.into()
        });
    }
    let result = open_dir(parent, leaf, device)?;
    control.check("syncParent")?;
    parent.directory.sync_all()?;
    Ok(result)
}
fn write_file(parent: &Root, leaf: &str, bytes: &[u8], control: &Control<'_>) -> Result<()> {
    control.check("fileStart")?;
    verify_dir(parent, None)?;
    let name = component(leaf)?;
    control.check("createFile")?;
    let fd = unsafe {
        libc::openat(
            parent.directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY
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
    let mut file = unsafe { File::from_raw_fd(fd) };
    control.check("chmodFile")?;
    if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut remaining = bytes;
    loop {
        control.check("writeFile")?;
        if remaining.is_empty() {
            break;
        }
        match file.write(remaining) {
            Ok(0) => return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into()),
            Ok(written) => remaining = &remaining[written..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    control.check("syncFile")?;
    file.sync_all()?;
    verify_dir(parent, None)?;
    Ok(())
}
fn verify_file(
    parent: &Root,
    leaf: &str,
    expected: &[u8],
    device: u64,
    control: &Control<'_>,
) -> Result<Metadata> {
    control.check("verifyFileStart")?;
    let name = component(leaf)?;
    let mut file = open_file(parent, leaf)?;
    let before = file.metadata()?;
    if !before.is_file()
        || before.dev() != device
        || before.nlink() != 1
        || before.uid() != unsafe { libc::geteuid() }
        || before.mode() & 0o7777 != 0o600
        || before.len() != expected.len() as u64
    {
        return Err(Error::Integrity);
    }
    let mut bytes = vec![];
    control.check("readFile")?;
    (&mut file)
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    if bytes != expected || stamp(&before) != stamp(&after) {
        return Err(Error::Integrity);
    }
    // Root::read rechecks the directory-relative leaf identity after reading.
    control.check("rereadFile")?;
    if parent
        .read(leaf, expected.len() as u64)?
        .ok_or(Error::Integrity)?
        .0
        != expected
    {
        return Err(Error::Integrity);
    }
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
        return Err(Error::SourceChanged);
    }
    let current = unsafe { current.assume_init() };
    if current.st_dev as u64 != before.dev() || current.st_ino != before.ino() {
        return Err(Error::SourceChanged);
    }
    Ok(before)
}
fn open_file(parent: &Root, leaf: &str) -> Result<File> {
    let name = component(leaf)?;
    let fd = unsafe {
        libc::openat(
            parent.directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn stamp(m: &Metadata) -> (u64, u64, u64, u32, i64, i64, i64, i64, u64) {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mode(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
        m.nlink(),
    )
}
fn names(root: &Root) -> Result<BTreeSet<String>> {
    names_controlled(root, &Control::new(&VolumeCancellation::default()))
}
fn names_controlled(root: &Root, control: &Control<'_>) -> Result<BTreeSet<String>> {
    control.check("readDirectoryStart")?;
    struct Directory(*mut libc::DIR);
    impl Drop for Directory {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    // openat(".") gives each scan an independent directory offset; dup would
    // share readdir offsets across concurrent inspections of the held root.
    let dot = CString::new(".").expect("fixed component");
    let fd = unsafe {
        libc::openat(
            root.directory.as_raw_fd(),
            dot.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        let error = std::io::Error::last_os_error();
        unsafe {
            libc::close(fd);
        }
        return Err(error.into());
    }
    let stream = Directory(stream);
    unsafe {
        libc::rewinddir(stream.0);
    }
    let mut names = BTreeSet::new();
    loop {
        control.check("readDirectoryEntry")?;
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
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }
            .to_str()
            .map_err(|_| Error::Integrity)?;
        if matches!(name, "." | "..") {
            continue;
        }
        if names.len() >= MAX_NODES {
            return Err(Error::SizeLimit);
        }
        names.insert(name.into());
    }
    Ok(names)
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
#[path = "qualification_fixture_tests.rs"]
mod tests;
