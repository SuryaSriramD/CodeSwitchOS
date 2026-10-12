use crate::{
    safe_fs::{self, Root},
    Error, Result,
};
use git2::{ObjectType, Repository, RepositoryInitOptions, RepositoryOpenFlags, Signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[path = "snapshot_archive.rs"]
mod archive;
pub use archive::{SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES, SNAPSHOT_ARCHIVE_VERSION};

#[path = "edited_tree.rs"]
mod edited;
pub use edited::*;

#[path = "worker_output.rs"]
mod worker_output;
pub use worker_output::{capture_worker_output, CapturedWorkerOutput};

#[path = "snapshot_merge.rs"]
mod merge;
pub use merge::{
    merge_snapshots, MergedSnapshotTree, MergedSnapshotTreeRecord, SnapshotMerge,
    SnapshotMergeConflict, SnapshotMergeConflictKind, SnapshotMergeInput, SnapshotMergeLimits,
    SnapshotMergeRecord,
};

#[path = "snapshot_materialization.rs"]
mod retained_materialization;
pub use retained_materialization::{
    MergedCheckPhase, MergedSnapshotMaterializationObservation,
    RetainedDependencySnapshotMaterializer, RetainedMergedSnapshotMaterializer,
    RetainedSnapshotMaterializer, SnapshotMaterializationIdentity,
    SnapshotMaterializationObservation, SnapshotMaterializationPolicy,
    SnapshotMaterializationRetention, SnapshotMutationGate, SnapshotMutationGuard,
    SnapshotMutationKind,
};

#[path = "candidate_destination.rs"]
mod candidate_destination;
pub use candidate_destination::{
    observe_candidate_destination, CandidateDestinationChange, CandidateDestinationEntry,
    CandidateDestinationIndexEntry, CandidateDestinationIssue, CandidateDestinationKind,
    CandidateDestinationLimits, CandidateDestinationObservation, CandidateDestinationRecord,
};

#[path = "candidate_application.rs"]
mod candidate_application;
pub use candidate_application::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotLimits {
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_files: usize,
}
impl Default for SnapshotLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 32 * 1024 * 1024,
            max_total_bytes: 256 * 1024 * 1024,
            max_files: 50_000,
        }
    }
}

fn check_cancellation(cancellation: Option<&crate::VolumeCancellation>) -> Result<()> {
    if cancellation.is_some_and(crate::VolumeCancellation::is_cancelled) {
        return Err(Error::HelperInterrupted(
            crate::HelperInterruption::Cancelled,
        ));
    }
    Ok(())
}

fn validate_limits(limits: SnapshotLimits) -> Result<()> {
    if limits.max_file_bytes > 1024 * 1024 * 1024
        || limits.max_total_bytes > 4 * 1024 * 1024 * 1024
        || limits.max_files > 100_000
    {
        return Err(Error::SizeLimit);
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Entry {
    path: String,
    executable: bool,
    data: Vec<u8>,
}

/// Immutable content and source observations. Persist only in encrypted app storage.
#[derive(Clone, Serialize, Deserialize)]
pub struct Snapshot {
    version: u32,
    id: String,
    source_root: PathBuf,
    source_identity: (u64, u64),
    source_head: Option<String>,
    selected_paths: Vec<String>,
    observed: BTreeMap<String, Option<String>>,
    entries: Vec<Entry>,
    limits: SnapshotLimits,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DriftReport {
    pub head_changed: bool,
    pub root_replaced: bool,
    pub changed_paths: Vec<String>,
}
impl DriftReport {
    pub fn is_clean(&self) -> bool {
        !self.head_changed && !self.root_replaced && self.changed_paths.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedRepository {
    pub root: PathBuf,
    pub snapshot_id: String,
    pub baseline_commit: String,
    pub baseline_tree: String,
    pub source_head: Option<String>,
}

impl Snapshot {
    /// Validate captured bytes and their identity without rereading the source repository.
    pub fn verify_integrity(&self) -> Result<()> {
        self.validate()
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn source_head(&self) -> Option<&str> {
        self.source_head.as_deref()
    }
    pub fn file_count(&self) -> usize {
        self.entries.len()
    }
    /// Read immutable captured content without following live filesystem paths.
    pub fn read_captured_file(&self, path: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|entry| entry.path == path)
            .map(|entry| entry.data.as_slice())
    }
    pub fn file_paths(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.path.as_str())
    }
    pub fn selected_paths(&self) -> &[String] {
        &self.selected_paths
    }

    /// Covers HEAD and the original tracked/explicitly selected paths, including omitted dirty files.
    /// Unselected untracked files and Git index-only changes are outside this observation scope.
    pub fn verify_source(&self) -> Result<DriftReport> {
        self.validate()?;
        let root = Root::open(&self.source_root)?;
        let replaced = safe_fs::identity(&root.directory.metadata()?) != self.source_identity;
        if replaced {
            return Ok(DriftReport {
                head_changed: false,
                root_replaced: true,
                changed_paths: Vec::new(),
            });
        }
        let repository = open_source(&root.path)?;
        let current = observe(&root, self.observed.keys(), self.limits.max_file_bytes)?;
        root.verify()?;
        Ok(DriftReport {
            head_changed: head(&repository)? != self.source_head,
            root_replaced: false,
            changed_paths: self
                .observed
                .iter()
                .filter(|(path, expected)| current.get(*path) != Some(*expected))
                .map(|(path, _)| path.clone())
                .collect(),
        })
    }

    fn validate(&self) -> Result<()> {
        self.validate_with_cancellation(None)
    }
    fn validate_with_cancellation(
        &self,
        cancellation: Option<&crate::VolumeCancellation>,
    ) -> Result<()> {
        check_cancellation(cancellation)?;
        validate_limits(self.limits)?;
        if self.version != 1 {
            return Err(Error::Integrity);
        }
        let mut size = 0u64;
        let mut previous = None;
        for entry in &self.entries {
            check_cancellation(cancellation)?;
            safe_fs::relative(Path::new(&entry.path))?;
            if previous
                .as_ref()
                .is_some_and(|previous: &String| previous >= &entry.path)
            {
                return Err(Error::Integrity);
            }
            previous = Some(entry.path.clone());
            if entry.data.len() as u64 > self.limits.max_file_bytes {
                return Err(Error::SizeLimit);
            }
            size = size
                .checked_add(entry.data.len() as u64)
                .ok_or(Error::SizeLimit)?;
        }
        if self.entries.len() > self.limits.max_files || size > self.limits.max_total_bytes {
            return Err(Error::SizeLimit);
        }
        let paths: BTreeSet<_> = self
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        for path in &paths {
            let mut parent = Path::new(path).parent();
            while let Some(value) = parent {
                if paths.contains(value.to_str().unwrap_or("")) {
                    return Err(Error::UnsafePath(path.to_string()));
                }
                parent = value.parent();
            }
        }
        for path in self.observed.keys().chain(self.selected_paths.iter()) {
            safe_fs::relative(Path::new(path))?;
        }
        if self.id != content_id_with_cancellation(&self.source_head, &self.entries, cancellation)?
        {
            return Err(Error::Integrity);
        }
        Ok(())
    }
}

/// Capture HEAD tree bytes, replacing only explicitly selected files with their current working bytes.
/// Selected tracked deletions are represented by absence. No Git executable, checkout, or filter is used.
/// This foundation rejects symlinks, submodules and special files instead of dereferencing them.
pub fn capture(source: &Path, selected: &[PathBuf], limits: SnapshotLimits) -> Result<Snapshot> {
    capture_at_head(source, selected, limits, None)
}
/// Fixed native callers preflight this exact immutable commit before entering.
/// Check the expected head before finding any commit/tree/blob, not after the
/// snapshot reader has already expanded a concurrently selected replacement.
pub(crate) fn capture_at_head(
    source: &Path,
    selected: &[PathBuf],
    limits: SnapshotLimits,
    expected_head: Option<&str>,
) -> Result<Snapshot> {
    validate_limits(limits)?;
    if selected.len() > limits.max_files {
        return Err(Error::SizeLimit);
    }
    let root = Root::open(source)?;
    let repository = open_source(&root.path)?;
    let source_head = head(&repository)?;
    if expected_head.is_some_and(|expected| source_head.as_deref() != Some(expected)) {
        return Err(Error::SourceChanged);
    }
    let mut entries = BTreeMap::new();
    let mut total = 0u64;
    if let Some(oid) = &source_head {
        let commit = repository.find_commit(git2::Oid::from_str(oid)?)?;
        read_tree(
            &repository,
            &commit.tree()?,
            "",
            &mut entries,
            limits,
            &mut total,
        )?;
    }
    let mut selected_paths = BTreeSet::new();
    for path in selected {
        selected_paths.insert(safe_fs::relative(path)?);
    }
    let paths: BTreeSet<_> = entries
        .keys()
        .chain(selected_paths.iter())
        .cloned()
        .collect();
    let before = observe(&root, paths.iter(), limits.max_file_bytes)?;
    for path in &selected_paths {
        match root.read(path, limits.max_file_bytes)? {
            Some((data, executable)) => {
                entries.insert(
                    path.clone(),
                    Entry {
                        path: path.clone(),
                        executable,
                        data,
                    },
                );
            }
            None if entries.contains_key(path) => {
                entries.remove(path);
            }
            None => {
                return Err(Error::UnsafePath(format!(
                    "selected path does not exist: {path}"
                )))
            }
        }
    }
    let after = observe(&root, paths.iter(), limits.max_file_bytes)?;
    if before != after || head(&repository)? != source_head {
        return Err(Error::SourceChanged);
    }
    // Compare overlay content to the final observation, closing a same-path replacement race.
    for path in &selected_paths {
        let overlay = entries.get(path).map(entry_fingerprint);
        if after.get(path) != Some(&overlay) {
            return Err(Error::SourceChanged);
        }
    }
    root.verify()?;
    let entries: Vec<_> = entries.into_values().collect();
    let captured_bytes = entries.iter().try_fold(0u64, |total, entry| {
        total
            .checked_add(entry.data.len() as u64)
            .ok_or(Error::SizeLimit)
    })?;
    if entries.len() > limits.max_files || captured_bytes > limits.max_total_bytes {
        return Err(Error::SizeLimit);
    }
    let snapshot = Snapshot {
        version: 1,
        id: content_id(&source_head, &entries)?,
        source_identity: safe_fs::identity(&root.directory.metadata()?),
        source_root: root.path,
        source_head,
        selected_paths: selected_paths.into_iter().collect(),
        observed: after,
        entries,
        limits,
    };
    snapshot.validate()?;
    Ok(snapshot)
}

fn open_source(path: &Path) -> Result<Repository> {
    let repository = Repository::open_ext(
        path,
        RepositoryOpenFlags::NO_SEARCH,
        std::iter::empty::<&Path>(),
    )?;
    if repository.is_bare()
        || repository
            .workdir()
            .map(Path::canonicalize)
            .transpose()?
            .as_deref()
            != Some(path)
    {
        return Err(Error::Unsupported(
            "a non-bare checkout root is required".into(),
        ));
    }
    Ok(repository)
}

fn head(repository: &Repository) -> Result<Option<String>> {
    match repository.head() {
        Ok(reference) => Ok(Some(reference.peel_to_commit()?.id().to_string())),
        Err(error)
            if error.code() == git2::ErrorCode::UnbornBranch
                || error.code() == git2::ErrorCode::NotFound =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn read_tree(
    repository: &Repository,
    tree: &git2::Tree<'_>,
    prefix: &str,
    entries: &mut BTreeMap<String, Entry>,
    limits: SnapshotLimits,
    total: &mut u64,
) -> Result<()> {
    for entry in tree {
        let name = entry
            .name()
            .ok_or_else(|| Error::UnsafePath("non-UTF8 Git tree path".into()))?;
        let path = safe_fs::relative(Path::new(&format!("{prefix}{name}")))?;
        match (entry.kind(), entry.filemode()) {
            (Some(ObjectType::Tree), 0o040000) => read_tree(
                repository,
                &repository.find_tree(entry.id())?,
                &format!("{path}/"),
                entries,
                limits,
                total,
            )?,
            (Some(ObjectType::Blob), mode @ (0o100644 | 0o100755)) => {
                let blob = repository.find_blob(entry.id())?;
                *total = total
                    .checked_add(blob.size() as u64)
                    .ok_or(Error::SizeLimit)?;
                if blob.size() as u64 > limits.max_file_bytes
                    || *total > limits.max_total_bytes
                    || entries.len() >= limits.max_files
                {
                    return Err(Error::SizeLimit);
                }
                entries.insert(
                    path.clone(),
                    Entry {
                        path,
                        executable: mode == 0o100755,
                        data: blob.content().to_vec(),
                    },
                );
            }
            _ => {
                return Err(Error::Unsupported(format!(
                    "symlink, submodule, or special Git entry: {path}"
                )))
            }
        }
    }
    Ok(())
}

fn observe<'a>(
    root: &Root,
    paths: impl Iterator<Item = &'a String>,
    limit: u64,
) -> Result<BTreeMap<String, Option<String>>> {
    let mut observations = BTreeMap::new();
    for path in paths {
        observations.insert(
            path.clone(),
            root.read(path, limit)?.map(|(data, executable)| {
                entry_fingerprint(&Entry {
                    path: path.clone(),
                    data,
                    executable,
                })
            }),
        );
    }
    Ok(observations)
}

fn entry_fingerprint(entry: &Entry) -> String {
    let mut hash = Sha256::new();
    hash.update(if entry.executable {
        b"executable\0".as_slice()
    } else {
        b"regular\0".as_slice()
    });
    hash.update(&entry.data);
    hex::encode(hash.finalize())
}

fn content_id(head: &Option<String>, entries: &[Entry]) -> Result<String> {
    content_id_with_cancellation(head, entries, None)
}
fn content_id_with_cancellation(
    head: &Option<String>,
    entries: &[Entry],
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<String> {
    // Streaming preserves the original digest format without a large JSON buffer.
    struct HashWriter<'a>(Sha256, Option<&'a crate::VolumeCancellation>);
    impl Write for HashWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.1.is_some_and(crate::VolumeCancellation::is_cancelled) {
                return Err(std::io::Error::other("worker output capture cancelled"));
            }
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    check_cancellation(cancellation)?;
    let mut writer = HashWriter(Sha256::new(), cancellation);
    let result = serde_json::to_writer(&mut writer, &(1, head, entries));
    check_cancellation(cancellation)?;
    result?;
    Ok(hex::encode(writer.0.finalize()))
}

/// Provision a fresh independent repository. The destination's parent must be app-owned/private.
/// Never modifies an existing destination and never shares source metadata, objects or hardlinks.
pub fn materialize(snapshot: &Snapshot, destination: &Path) -> Result<ManagedRepository> {
    snapshot.validate()?;
    let name = destination
        .file_name()
        .ok_or_else(|| Error::UnsafePath("destination name".into()))?;
    safe_fs::relative(Path::new(name))?;
    let parent = Root::open(
        destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    if fs::symlink_metadata(parent.path.join(name)).is_ok() {
        return Err(Error::DestinationExists);
    }
    let temporary = tempfile::Builder::new()
        .prefix(".codeswitch-provision-")
        .tempdir_in(&parent.path)?;
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700))?;
    for entry in &snapshot.entries {
        let path = temporary.path().join(&entry.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if entry.executable { 0o700 } else { 0o600 })
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)?;
        file.write_all(&entry.data)?;
        file.sync_all()?;
    }
    let mut options = RepositoryInitOptions::new();
    options
        .external_template(false)
        .no_reinit(true)
        .initial_head("codeswitch-baseline");
    let repository = Repository::init_opts(temporary.path(), &options)?;
    let disabled_hooks = repository.path().join("disabled-hooks");
    fs::create_dir(&disabled_hooks)?;
    let mut config = repository.config()?;
    // Relative to the worktree: remains valid after publication of the temporary directory.
    config.set_str("core.hooksPath", ".git/disabled-hooks")?;
    config.set_bool("core.autocrlf", false)?;
    drop(config);
    let tree_oid = build_tree(&repository, &snapshot.entries, "")?;
    let tree = repository.find_tree(tree_oid)?;
    let signature = Signature::new(
        "CodeSwitchOS Snapshot",
        "snapshot@codeswitch.invalid",
        &git2::Time::new(0, 0),
    )?;
    let commit_oid = repository.commit(
        Some("HEAD"),
        &signature,
        &signature,
        &format!("CodeSwitchOS baseline {}\n", snapshot.id),
        &tree,
        &[],
    )?;
    let mut index = repository.index()?;
    index.read_tree(&tree)?;
    index.write()?;
    let result = ManagedRepository {
        root: parent.path.join(name),
        snapshot_id: snapshot.id.clone(),
        baseline_commit: commit_oid.to_string(),
        baseline_tree: tree_oid.to_string(),
        source_head: snapshot.source_head.clone(),
    };
    let mut manifest = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(repository.path().join("codeswitch-baseline.json"))?;
    serde_json::to_writer(&mut manifest, &result)?;
    manifest.sync_all()?;
    drop(index);
    drop(tree);
    drop(repository);
    sync_tree(temporary.path())?;
    parent.publish_directory(temporary.path().file_name().unwrap(), name)?;
    // The original temporary name no longer exists; prevent TempDir cleanup from touching reused names.
    let _ = temporary.keep();
    Ok(result)
}

/// Reopen an app-published, still-pristine baseline without checkout, filters, Git configuration,
/// source-repository reads, or object writes. Changed working files/index/HEAD require later drift
/// reconciliation, not adoption here. This does not qualify any provider's Git/tool configuration.
pub fn reopen_baseline(snapshot: &Snapshot, destination: &Path) -> Result<ManagedRepository> {
    snapshot.validate()?;
    let root = Root::open(destination)?;
    let git = Root::open(&root.path.join(".git"))?;
    let (manifest, _) = verify_baseline_ownership(snapshot, &root, &git, snapshot.limits)?;
    let commit_oid = git2::Oid::from_str(&manifest.baseline_commit)?;
    if git.read("HEAD", 1024)?.ok_or(Error::Integrity)?.0
        != b"ref: refs/heads/codeswitch-baseline\n"
        || git
            .read("refs/heads/codeswitch-baseline", 1024)?
            .ok_or(Error::Integrity)?
            .0
            != format!("{commit_oid}\n").as_bytes()
    {
        return Err(Error::Integrity);
    }
    // Index loading is local-file parsing; no checkout, refresh, filters, or write_tree calls.
    let index = git2::Index::open(&git.path.join("index"))?;
    if index.len() != snapshot.entries.len() || index.has_conflicts() {
        return Err(Error::Integrity);
    }
    for (index_entry, entry) in index.iter().zip(&snapshot.entries) {
        if index_entry.path != entry.path.as_bytes()
            || index_entry.mode != if entry.executable { 0o100755 } else { 0o100644 }
            || index_entry.id != git2::Oid::hash_object(ObjectType::Blob, &entry.data)?
            || index_entry.flags_extended & 0x6000 != 0
        {
            return Err(Error::Integrity);
        }
    }
    let mut files = BTreeSet::new();
    scan_baseline_files(&root.path, "", &mut files, snapshot.limits, true)?;
    if files
        != snapshot
            .entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect()
    {
        return Err(Error::Integrity);
    }
    for entry in &snapshot.entries {
        let actual = root
            .read(&entry.path, snapshot.limits.max_file_bytes)?
            .ok_or(Error::Integrity)?;
        if actual.0 != entry.data || actual.1 != entry.executable {
            return Err(Error::Integrity);
        }
    }
    git.verify()?;
    root.verify()?;
    Ok(manifest)
}

/// Verify immutable app ownership and baseline objects without requiring current
/// HEAD, index or working files to remain pristine. Used by the read-only edited
/// observer; this function does not adopt edits or create execution authority.
fn verify_baseline_ownership(
    snapshot: &Snapshot,
    root: &Root,
    git: &Root,
    metadata_limits: SnapshotLimits,
) -> Result<(ManagedRepository, git2::Odb<'static>)> {
    verify_baseline_ownership_cancellable(snapshot, root, git, metadata_limits, None)
}
fn verify_baseline_ownership_cancellable(
    snapshot: &Snapshot,
    root: &Root,
    git: &Root,
    metadata_limits: SnapshotLimits,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<(ManagedRepository, git2::Odb<'static>)> {
    use std::os::unix::fs::MetadataExt;
    check_cancellation(cancellation)?;
    if git.directory.metadata()?.dev() != root.directory.metadata()?.dev() {
        return Err(Error::Integrity);
    }
    // No symlinked metadata, hardlinks, alternate stores, external Git dirs, or special files.
    let mut metadata_files = BTreeSet::new();
    scan_baseline_files_cancellable(
        &git.path,
        "",
        &mut metadata_files,
        metadata_limits,
        false,
        cancellation,
    )?;
    for prohibited in [
        "commondir",
        "gitdir",
        "objects/info/alternates",
        "objects/info/http-alternates",
    ] {
        if metadata_files.contains(prohibited) {
            return Err(Error::Integrity);
        }
    }
    let manifest_bytes = git
        .read("codeswitch-baseline.json", 64 * 1024)?
        .ok_or(Error::Integrity)?
        .0;
    let manifest: ManagedRepository = serde_json::from_slice(&manifest_bytes)?;
    if manifest.root != root.path
        || manifest.snapshot_id != snapshot.id
        || manifest.source_head != snapshot.source_head
    {
        return Err(Error::Integrity);
    }
    // ODB access deliberately bypasses repository/config discovery, including config includes.
    let odb = git2::Odb::new()?;
    // This is an in-memory reader with one verified local object directory. It does not
    // install an on-disk alternate or share object storage with another repository.
    odb.add_disk_alternate(git.path.join("objects").to_str().ok_or(Error::Integrity)?)?;
    let tree_oid = verify_snapshot_objects(&odb, &snapshot.entries, "", cancellation)?;
    let commit_bytes = format!(
        "tree {tree_oid}\nauthor CodeSwitchOS Snapshot <snapshot@codeswitch.invalid> 0 +0000\ncommitter CodeSwitchOS Snapshot <snapshot@codeswitch.invalid> 0 +0000\n\nCodeSwitchOS baseline {}\n", snapshot.id
    );
    let commit_oid = verify_object(
        &odb,
        ObjectType::Commit,
        commit_bytes.as_bytes(),
        cancellation,
    )?;
    if manifest.baseline_tree != tree_oid.to_string()
        || manifest.baseline_commit != commit_oid.to_string()
    {
        return Err(Error::Integrity);
    }
    git.verify()?;
    root.verify()?;
    Ok((manifest, odb))
}

fn scan_baseline_files(
    root: &Path,
    prefix: &str,
    files: &mut BTreeSet<String>,
    limits: SnapshotLimits,
    skip_git: bool,
) -> Result<()> {
    scan_baseline_files_cancellable(root, prefix, files, limits, skip_git, None)
}
fn scan_baseline_files_cancellable(
    root: &Path,
    prefix: &str,
    files: &mut BTreeSet<String>,
    limits: SnapshotLimits,
    skip_git: bool,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<()> {
    use std::{
        ffi::{CStr, CString},
        os::unix::{
            fs::MetadataExt,
            io::{AsRawFd, FromRawFd, IntoRawFd},
        },
    };
    struct ScanBudget {
        nodes: usize,
        bytes: u64,
    }
    struct Directory(*mut libc::DIR);
    impl Drop for Directory {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    fn scan(
        directory: &File,
        prefix: &str,
        files: &mut BTreeSet<String>,
        limits: SnapshotLimits,
        skip_git: bool,
        budget: &mut ScanBudget,
        cancellation: Option<&crate::VolumeCancellation>,
    ) -> Result<()> {
        check_cancellation(cancellation)?;
        if prefix.split('/').count() > 128 {
            return Err(Error::SizeLimit);
        }
        let descriptor = directory.try_clone()?.into_raw_fd();
        let stream = unsafe { libc::fdopendir(descriptor) };
        if stream.is_null() {
            let error = std::io::Error::last_os_error();
            unsafe {
                libc::close(descriptor);
            }
            return Err(error.into());
        }
        let stream = Directory(stream);
        unsafe {
            libc::rewinddir(stream.0);
        }
        loop {
            check_cancellation(cancellation)?;
            // Clear errno before readdir so end-of-directory and an I/O failure remain distinct.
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
            if matches!(name, "." | "..") || (skip_git && prefix.is_empty() && name == ".git") {
                continue;
            }
            budget.nodes += 1;
            if budget.nodes > limits.max_files.saturating_mul(8).saturating_add(1024) {
                return Err(Error::SizeLimit);
            }
            let path = format!("{prefix}{name}");
            safe_fs::relative(Path::new(&path))?;
            let name = CString::new(name).map_err(|_| Error::Integrity)?;
            let descriptor = unsafe {
                libc::openat(
                    directory.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
                )
            };
            if descriptor < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let file = unsafe { File::from_raw_fd(descriptor) };
            let metadata = file.metadata()?;
            if metadata.dev() != directory.metadata()?.dev() {
                return Err(Error::Integrity);
            }
            if metadata.is_dir() {
                scan(
                    &file,
                    &format!("{path}/"),
                    files,
                    limits,
                    false,
                    budget,
                    cancellation,
                )?;
            } else if metadata.is_file() && metadata.nlink() == 1 {
                budget.bytes = budget
                    .bytes
                    .checked_add(metadata.len())
                    .ok_or(Error::SizeLimit)?;
                if budget.bytes
                    > limits
                        .max_total_bytes
                        .saturating_mul(2)
                        .saturating_add(16 * 1024 * 1024)
                {
                    return Err(Error::SizeLimit);
                }
                files.insert(path);
            } else {
                return Err(Error::Integrity);
            }
        }
        Ok(())
    }
    let root = Root::open(root)?;
    scan(
        &root.directory,
        prefix,
        files,
        limits,
        skip_git,
        &mut ScanBudget { nodes: 0, bytes: 0 },
        cancellation,
    )?;
    root.verify()
}

fn verify_object(
    odb: &git2::Odb<'_>,
    kind: ObjectType,
    bytes: &[u8],
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<git2::Oid> {
    check_cancellation(cancellation)?;
    let oid = git2::Oid::hash_object(kind, bytes)?;
    if odb.read_header(oid)? != (bytes.len(), kind) {
        return Err(Error::Integrity);
    }
    let object = odb.read(oid)?;
    if object.kind() != kind || object.data() != bytes {
        return Err(Error::Integrity);
    }
    Ok(oid)
}

fn verify_snapshot_objects(
    odb: &git2::Odb<'_>,
    entries: &[Entry],
    prefix: &str,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<git2::Oid> {
    check_cancellation(cancellation)?;
    let mut values = BTreeMap::new();
    let mut directories = BTreeSet::new();
    for entry in entries
        .iter()
        .filter(|entry| entry.path.starts_with(prefix))
    {
        check_cancellation(cancellation)?;
        let relative = &entry.path[prefix.len()..];
        if let Some((directory, _)) = relative.split_once('/') {
            directories.insert(directory);
        } else {
            let oid = verify_object(odb, ObjectType::Blob, &entry.data, cancellation)?;
            values.insert(
                relative.to_string(),
                (
                    if entry.executable { "100755" } else { "100644" },
                    relative.to_string(),
                    oid,
                ),
            );
        }
    }
    for directory in directories {
        let oid =
            verify_snapshot_objects(odb, entries, &format!("{prefix}{directory}/"), cancellation)?;
        values.insert(
            format!("{directory}/"),
            ("40000", directory.to_string(), oid),
        );
    }
    let mut bytes = Vec::new();
    for (mode, name, oid) in values.into_values() {
        bytes.extend_from_slice(format!("{mode} {name}\0").as_bytes());
        bytes.extend_from_slice(oid.as_bytes());
    }
    verify_object(odb, ObjectType::Tree, &bytes, cancellation)
}

fn build_tree(repository: &Repository, entries: &[Entry], prefix: &str) -> Result<git2::Oid> {
    let mut builder = repository.treebuilder(None)?;
    let mut directories = BTreeSet::new();
    for entry in entries
        .iter()
        .filter(|entry| entry.path.starts_with(prefix))
    {
        let relative = &entry.path[prefix.len()..];
        if let Some((directory, _)) = relative.split_once('/') {
            directories.insert(directory);
        } else {
            builder.insert(
                relative,
                repository.blob(&entry.data)?,
                if entry.executable { 0o100755 } else { 0o100644 },
            )?;
        }
    }
    for directory in directories {
        builder.insert(
            directory,
            build_tree(repository, entries, &format!("{prefix}{directory}/"))?,
            0o040000,
        )?;
    }
    Ok(builder.write()?)
}

fn sync_tree(root: &Path) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path())?;
        } else if entry.file_type()?.is_file() {
            File::open(entry.path())?.sync_all()?;
        } else {
            return Err(Error::UnsafePath(entry.path().display().to_string()));
        }
    }
    File::open(root)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
