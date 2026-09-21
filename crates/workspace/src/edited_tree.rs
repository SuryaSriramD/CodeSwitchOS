//! Read-only edited-workspace observations. A caller must independently fence
//! writers and prove quiescence before using these facts for recovery.
use super::*;
use std::os::{fd::BorrowedFd, unix::fs::MetadataExt};

#[path = "edited_tree_git.rs"]
mod git;

/// Trusted core limits may be reduced, never increased above these defaults.
#[derive(Debug, Clone, Copy)]
pub struct EditedTreeLimits {
    pub max_files: usize,
    pub max_file_bytes: u64,
    /// Per baseline/current HEAD/index/worktree file set, not a combined total.
    pub max_total_bytes: u64,
    pub max_git_files: usize,
    pub max_git_file_bytes: u64,
    pub max_git_bytes: u64,
    pub max_index_bytes: u64,
}
impl Default for EditedTreeLimits {
    fn default() -> Self {
        Self {
            max_files: 50_000,
            max_file_bytes: 32 * 1024 * 1024,
            max_total_bytes: 256 * 1024 * 1024,
            max_git_files: 100_000,
            max_git_file_bytes: 64 * 1024 * 1024,
            max_git_bytes: 512 * 1024 * 1024,
            max_index_bytes: 16 * 1024 * 1024,
        }
    }
}
impl EditedTreeLimits {
    fn validate(self) -> Result<()> {
        let cap = Self::default();
        if self.max_files == 0
            || self.max_files > cap.max_files
            || self.max_file_bytes == 0
            || self.max_file_bytes > cap.max_file_bytes
            || self.max_total_bytes == 0
            || self.max_total_bytes > cap.max_total_bytes
            || self.max_git_files == 0
            || self.max_git_files > cap.max_git_files
            || self.max_git_file_bytes == 0
            || self.max_git_file_bytes > cap.max_git_file_bytes
            || self.max_git_bytes == 0
            || self.max_git_bytes > cap.max_git_bytes
            || self.max_index_bytes == 0
            || self.max_index_bytes > cap.max_index_bytes
        {
            return Err(Error::SizeLimit);
        }
        Ok(())
    }
    fn work(self) -> SnapshotLimits {
        SnapshotLimits {
            max_files: self.max_files,
            max_file_bytes: self.max_file_bytes,
            max_total_bytes: self.max_total_bytes,
        }
    }
    fn metadata(self) -> SnapshotLimits {
        SnapshotLimits {
            max_files: self.max_git_files,
            max_file_bytes: self.max_git_file_bytes,
            max_total_bytes: self.max_git_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedDirectoryIdentity {
    pub device: u64,
    pub inode: u64,
    pub created_ns: Option<u64>,
}
impl ObservedDirectoryIdentity {
    fn from_file(file: &File) -> Result<Self> {
        let metadata = file.metadata()?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            created_ns: metadata
                .created()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| u64::try_from(d.as_nanos()).ok()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileFingerprint {
    pub git_object_id: String,
    pub content_hash: String,
    pub bytes: u64,
    pub executable: bool,
}
impl FileFingerprint {
    /// Describe exact bytes and a mode without filesystem access or authority.
    pub fn from_bytes(bytes: &[u8], executable: bool) -> Result<Self> {
        Self::new(bytes, executable)
    }
    pub(super) fn new(bytes: &[u8], executable: bool) -> Result<Self> {
        Ok(Self {
            git_object_id: git2::Oid::hash_object(ObjectType::Blob, bytes)?.to_string(),
            content_hash: hash(bytes),
            bytes: bytes.len() as u64,
            executable,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitIndexEntry {
    pub stage: u8,
    pub assume_valid: bool,
    pub file: FileFingerprint,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadObservation {
    pub symbolic_ref: Option<String>,
    pub commit: Option<String>,
    pub tree: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PathChange {
    Unchanged,
    Added,
    Modified,
    Deleted,
    Conflicted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedPath {
    pub path: String,
    pub baseline: Option<FileFingerprint>,
    pub head: Option<FileFingerprint>,
    pub index: Vec<GitIndexEntry>,
    pub working: Option<FileFingerprint>,
    pub staged: PathChange,
    pub unstaged: PathChange,
    pub baseline_changed: bool,
    /// An existing working file absent from the index, including staged removal.
    pub untracked: bool,
    pub conflicted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditedTreeRecord {
    pub version: u32,
    pub root: PathBuf,
    pub root_identity: ObservedDirectoryIdentity,
    pub git_identity: ObservedDirectoryIdentity,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub baseline_commit: String,
    pub baseline_tree: String,
    pub head: HeadObservation,
    pub head_changed: bool,
    pub index_digest: String,
    pub index_has_conflicts: bool,
    pub working_tree_digest: String,
    pub git_metadata_digest: String,
    pub working_file_count: usize,
    pub working_raw_bytes: u64,
    pub paths: Vec<ObservedPath>,
}

/// Immutable facts only. No Deserialize or handle/writer activation constructor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditedTreeObservation {
    digest: String,
    record: EditedTreeRecord,
}
impl EditedTreeObservation {
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn record(&self) -> &EditedTreeRecord {
        &self.record
    }
}

/// Observe an app-owned repository through the caller's retained root descriptor.
/// All reads are bounded and no Git process/config discovery, checkout, reset,
/// object/index write, hook or filter runs. Two matching passes detect ordinary
/// drift; they are NOT an atomic snapshot, quiescence or hostile-writer proof.
pub fn observe_edited_tree(
    snapshot: &Snapshot,
    baseline: &ManagedRepository,
    held_root: BorrowedFd<'_>,
    limits: EditedTreeLimits,
) -> Result<EditedTreeObservation> {
    observe_inner(snapshot, baseline, held_root, limits, &mut || {})
}

/// Preliminary observation for immutable worker-output capture. Enforces the
/// producer's stricter object-layout restrictions before ODB access, even though
/// bytes are not retained. Cancellation cannot interrupt an in-progress syscall.
pub fn observe_worker_output_tree(
    snapshot: &Snapshot,
    baseline: &ManagedRepository,
    held_root: BorrowedFd<'_>,
    limits: EditedTreeLimits,
    cancellation: &crate::VolumeCancellation,
) -> Result<EditedTreeObservation> {
    observe_collect(
        snapshot,
        baseline,
        held_root,
        limits,
        &mut || {},
        &mut None,
        Some(cancellation),
    )
}

fn observe_inner(
    snapshot: &Snapshot,
    baseline: &ManagedRepository,
    held_root: BorrowedFd<'_>,
    limits: EditedTreeLimits,
    between_passes: &mut impl FnMut(),
) -> Result<EditedTreeObservation> {
    observe_collect(
        snapshot,
        baseline,
        held_root,
        limits,
        between_passes,
        &mut None,
        None,
    )
}

/// Used only by the immutable output producer. The ordinary observer discards
/// file bytes as before; this path retains the exact bounded first working pass.
pub(super) fn observe_retaining(
    snapshot: &Snapshot,
    baseline: &ManagedRepository,
    held_root: BorrowedFd<'_>,
    limits: EditedTreeLimits,
    between_passes: &mut impl FnMut(),
    cancellation: &crate::VolumeCancellation,
) -> Result<(EditedTreeObservation, Vec<Entry>)> {
    let mut retained = Some(Vec::new());
    let observation = observe_collect(
        snapshot,
        baseline,
        held_root,
        limits,
        between_passes,
        &mut retained,
        Some(cancellation),
    )?;
    Ok((observation, retained.expect("retention enabled")))
}

fn observe_collect(
    snapshot: &Snapshot,
    baseline: &ManagedRepository,
    held_root: BorrowedFd<'_>,
    limits: EditedTreeLimits,
    between_passes: &mut impl FnMut(),
    retained: &mut Option<Vec<Entry>>,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<EditedTreeObservation> {
    check_cancellation(cancellation)?;
    limits.validate()?;
    snapshot.validate_with_cancellation(cancellation)?;
    if snapshot.entries.len() > limits.max_files
        || snapshot
            .entries
            .iter()
            .any(|e| e.data.len() as u64 > limits.max_file_bytes)
        || snapshot
            .entries
            .iter()
            .map(|e| e.data.len() as u64)
            .sum::<u64>()
            > limits.max_total_bytes
    {
        return Err(Error::SizeLimit);
    }
    let held = File::from(held_root.try_clone_to_owned()?);
    let root = Root::open(&baseline.root)?;
    if !held.metadata()?.is_dir()
        || safe_fs::identity(&held.metadata()?) != safe_fs::identity(&root.directory.metadata()?)
    {
        return Err(Error::SourceChanged);
    }
    let git_root = Root::open(&root.path.join(".git"))?;
    let root_identity = ObservedDirectoryIdentity::from_file(&held)?;
    let git_identity = ObservedDirectoryIdentity::from_file(&git_root.directory)?;
    let metadata = read_files(&git_root, limits.metadata(), false, cancellation)?;
    // Token-bearing paths are exclusively output staging (preliminary or
    // retaining). Ordinary observe_edited_tree keeps its legacy None path.
    if cancellation.is_some() {
        super::worker_output::validate_output_metadata(&metadata)?;
    }
    git::validate_metadata(&git_root, &metadata, cancellation)?;
    let (manifest, odb) = verify_baseline_ownership_cancellable(
        snapshot,
        &root,
        &git_root,
        limits.metadata(),
        cancellation,
    )?;
    if serde_json::to_value(&manifest)? != serde_json::to_value(baseline)? {
        return Err(Error::Integrity);
    }
    let baseline_files = snapshot
        .entries
        .iter()
        .map(|entry| {
            check_cancellation(cancellation)?;
            Ok((
                entry.path.clone(),
                FileFingerprint::new(&entry.data, entry.executable)?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let (head, head_files) = git::read_head(&git_root, &odb, limits, cancellation)?;
    check_cancellation(cancellation)?;
    let index_bytes = git_root
        .read("index", limits.max_index_bytes)?
        .ok_or(Error::Integrity)?
        .0;
    if metadata
        .get("index")
        .map(|value| value.content_hash.as_str())
        != Some(hash(&index_bytes).as_str())
    {
        return Err(Error::SourceChanged);
    }
    let index = git::read_index(&index_bytes, &odb, limits, cancellation)?;
    let working = read_files_retaining(&root, limits.work(), true, retained, cancellation)?;
    between_passes();
    check_cancellation(cancellation)?;
    // Include all metadata bytes, refs/config/index/objects, in the stability
    // comparison. No ignored files, attributes or filter policy is consulted.
    if read_files(&git_root, limits.metadata(), false, cancellation)? != metadata
        || read_files(&root, limits.work(), true, cancellation)? != working
    {
        return Err(Error::SourceChanged);
    }
    git_root.verify()?;
    root.verify()?;
    if ObservedDirectoryIdentity::from_file(&held)? != root_identity
        || ObservedDirectoryIdentity::from_file(&git_root.directory)? != git_identity
    {
        return Err(Error::SourceChanged);
    }
    let names = baseline_files
        .keys()
        .chain(head_files.keys())
        .chain(index.keys())
        .chain(working.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    if names.len() > limits.max_files {
        return Err(Error::SizeLimit);
    }
    let paths = names
        .into_iter()
        .map(|path| {
            let baseline = baseline_files.get(&path).cloned();
            let head = head_files.get(&path).cloned();
            let entries = index.get(&path).cloned().unwrap_or_default();
            let staged_file = entries
                .iter()
                .find(|entry| entry.stage == 0)
                .map(|entry| &entry.file);
            let working = working.get(&path).cloned();
            let conflicted = entries.iter().any(|entry| entry.stage != 0);
            ObservedPath {
                path,
                staged: if conflicted {
                    PathChange::Conflicted
                } else {
                    change(head.as_ref(), staged_file)
                },
                unstaged: if conflicted {
                    PathChange::Conflicted
                } else {
                    change(staged_file, working.as_ref())
                },
                baseline_changed: baseline != working,
                untracked: entries.is_empty() && working.is_some(),
                conflicted,
                baseline,
                head,
                index: entries,
                working,
            }
        })
        .collect::<Vec<_>>();
    let record = EditedTreeRecord {
        version: 1,
        root: root.path,
        root_identity,
        git_identity,
        snapshot_id: snapshot.id.clone(),
        capture_digest: snapshot.capture_digest_cancellable(cancellation)?,
        baseline_commit: manifest.baseline_commit.clone(),
        baseline_tree: manifest.baseline_tree,
        head_changed: head.commit.as_ref() != Some(&manifest.baseline_commit)
            || head.symbolic_ref.as_deref() != Some("refs/heads/codeswitch-baseline"),
        head,
        index_digest: hash(&index_bytes),
        index_has_conflicts: paths.iter().any(|path| path.conflicted),
        working_tree_digest: json_hash(&working)?,
        git_metadata_digest: json_hash(&metadata)?,
        working_file_count: working.len(),
        working_raw_bytes: working.values().map(|file| file.bytes).sum(),
        paths,
    };
    Ok(EditedTreeObservation {
        digest: json_hash(&record)?,
        record,
    })
}

fn read_files(
    root: &Root,
    limits: SnapshotLimits,
    skip_git: bool,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<BTreeMap<String, FileFingerprint>> {
    read_files_retaining(root, limits, skip_git, &mut None, cancellation)
}

fn read_files_retaining(
    root: &Root,
    limits: SnapshotLimits,
    skip_git: bool,
    retained: &mut Option<Vec<Entry>>,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<BTreeMap<String, FileFingerprint>> {
    let mut paths = BTreeSet::new();
    scan_baseline_files_cancellable(&root.path, "", &mut paths, limits, skip_git, cancellation)?;
    if paths.len() > limits.max_files {
        return Err(Error::SizeLimit);
    }
    let mut bytes = 0u64;
    let mut files = BTreeMap::new();
    for path in paths {
        check_cancellation(cancellation)?;
        let (data, executable) = root
            .read(&path, limits.max_file_bytes)?
            .ok_or(Error::SourceChanged)?;
        bytes = bytes
            .checked_add(data.len() as u64)
            .ok_or(Error::SizeLimit)?;
        if bytes > limits.max_total_bytes {
            return Err(Error::SizeLimit);
        }
        check_cancellation(cancellation)?;
        files.insert(path.clone(), FileFingerprint::new(&data, executable)?);
        if let Some(entries) = retained.as_mut() {
            entries.push(Entry {
                path,
                executable,
                data,
            });
        }
    }
    root.verify()?;
    Ok(files)
}
fn change(before: Option<&FileFingerprint>, after: Option<&FileFingerprint>) -> PathChange {
    match (before, after) {
        (None, None) => PathChange::Unchanged,
        (None, Some(_)) => PathChange::Added,
        (Some(_), None) => PathChange::Deleted,
        (Some(a), Some(b)) if a == b => PathChange::Unchanged,
        _ => PathChange::Modified,
    }
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn json_hash(value: &impl Serialize) -> Result<String> {
    Ok(hash(&serde_json::to_vec(value)?))
}

#[cfg(test)]
#[path = "edited_tree_tests.rs"]
mod tests;
