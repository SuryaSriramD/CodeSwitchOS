//! Pure, conservative three-way merging of complete immutable file sets.
//! No repository, process, physical destination, authority or source observation
//! is created. A clean result is still an unreviewed integration candidate.
use super::*;
use crate::VolumeCancellation;

const CHUNK: usize = 64 * 1024;
const MAX_PATHS: usize = 100_000;
const MAX_METADATA: usize = SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES;

/// Bounds apply to each input and the complete candidate. Existing input bytes
/// are borrowed; at most one candidate's bytes are copied. Union/metadata caps
/// also bound unresolved conflict reporting; reports are never truncated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotMergeLimits {
    pub snapshot: SnapshotLimits,
    pub max_union_paths: usize,
    pub max_path_bytes: usize,
    pub max_metadata_bytes: usize,
}
impl Default for SnapshotMergeLimits {
    fn default() -> Self {
        Self {
            snapshot: SnapshotLimits::default(),
            max_union_paths: MAX_PATHS,
            max_path_bytes: MAX_METADATA,
            max_metadata_bytes: MAX_METADATA,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotMergeInput {
    pub snapshot_id: String,
    pub capture_digest: String,
    pub working_tree_digest: String,
    pub file_count: usize,
    pub raw_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SnapshotMergeConflictKind {
    Content,
    ExecutableMode,
    DeleteModify,
    DirectoryFile,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotMergeConflict {
    pub path: String,
    pub reasons: Vec<SnapshotMergeConflictKind>,
    /// Topmost colliding file path; equal to `path` for that ancestor's entry.
    pub collision_root: Option<String>,
    pub baseline: Option<FileFingerprint>,
    pub left: Option<FileFingerprint>,
    pub right: Option<FileFingerprint>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergedSnapshotTreeRecord {
    /// Existing Snapshot content-id encoding with source_head=None. This is a
    /// content identifier, not a fabricated captured Snapshot or provenance.
    pub content_digest: String,
    /// Exactly the edited-tree observer's sorted fingerprint-map SHA-256.
    pub working_tree_digest: String,
    pub file_count: usize,
    pub raw_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotMergeRecord {
    pub version: u32,
    pub baseline: SnapshotMergeInput,
    pub left: SnapshotMergeInput,
    pub right: SnapshotMergeInput,
    pub limits: SnapshotMergeLimits,
    pub candidate: Option<MergedSnapshotTreeRecord>,
    pub conflicts: Vec<SnapshotMergeConflict>,
    pub execution_available: bool,
}

/// Exact bytes/modes with no source-root, captured identity or writer capability.
/// A later authenticated materialization adapter must bind this data separately.
///
/// ```compile_fail
/// use codeswitch_workspace::MergedSnapshotTree;
/// let tree: MergedSnapshotTree = serde_json::from_str("{}").unwrap();
/// ```
pub struct MergedSnapshotTree {
    record: MergedSnapshotTreeRecord,
    entries: Vec<Entry>,
}
impl MergedSnapshotTree {
    pub(super) fn materialization_entries(&self) -> &[Entry] {
        &self.entries
    }
    pub fn record(&self) -> &MergedSnapshotTreeRecord {
        &self.record
    }
    /// Sorted exact relative UTF-8 path, raw bytes and executable bit. No filters
    /// or normalization occur. File contents remain sensitive application data.
    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8], bool)> {
        self.entries
            .iter()
            .map(|e| (e.path.as_str(), e.data.as_slice(), e.executable))
    }
}
pub struct SnapshotMerge {
    record: SnapshotMergeRecord,
    digest: String,
    candidate: Option<MergedSnapshotTree>,
}
impl SnapshotMerge {
    pub fn record(&self) -> &SnapshotMergeRecord {
        &self.record
    }
    /// SHA-256 of ("snapshotMergeV1", record), excluding this derived digest.
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn candidate(&self) -> Option<&MergedSnapshotTree> {
        self.candidate.as_ref()
    }
}

struct Input<'a> {
    snapshot: &'a Snapshot,
    files: BTreeMap<&'a str, FileFingerprint>,
    record: SnapshotMergeInput,
}
#[derive(Clone, Copy)]
struct Selection<'a> {
    entry: &'a Entry,
    executable: bool,
}
#[derive(Default)]
struct Conflict {
    reasons: BTreeSet<SnapshotMergeConflictKind>,
    collision_root: Option<String>,
}

/// Inputs describe complete file sets: absence means deletion. Equal edits and
/// one-sided edits merge; existing content and executable bits merge separately.
/// Divergent byte edits (including text) and delete/modify remain conflicts.
/// Empty directories, rename inference and textual hunk resolution are outside
/// this representation. Any conflict suppresses the complete candidate.
///
/// This checks immutable archive integrity, not authenticity, common ancestry,
/// physical completeness, source quiescence, approval or current eligibility.
/// Callers must authenticate the selected baseline and both exact artifacts.
pub fn merge_snapshots(
    baseline: &Snapshot,
    left: &Snapshot,
    right: &Snapshot,
    limits: SnapshotMergeLimits,
    cancellation: &VolumeCancellation,
) -> Result<SnapshotMerge> {
    checkpoint(cancellation, "begin")?;
    validate_limits(limits.snapshot)?;
    if limits.max_union_paths > MAX_PATHS
        || limits.max_path_bytes > MAX_METADATA
        || limits.max_metadata_bytes > MAX_METADATA
    {
        return Err(Error::SizeLimit);
    }
    // Sequential short-circuiting: no later input is inspected after failure.
    let inputs = [
        inspect(baseline, limits, cancellation)?,
        inspect(left, limits, cancellation)?,
        inspect(right, limits, cancellation)?,
    ];
    merge_inputs(inputs, limits, cancellation)
}

fn merge_inputs(
    inputs: [Input<'_>; 3],
    limits: SnapshotMergeLimits,
    stop: &VolumeCancellation,
) -> Result<SnapshotMerge> {
    let mut paths: BTreeMap<&str, [Option<&Entry>; 3]> = BTreeMap::new();
    let mut path_bytes = 0usize;
    for (side, input) in inputs.iter().enumerate() {
        for entry in &input.snapshot.entries {
            checkpoint(stop, "union")?;
            if !paths.contains_key(entry.path.as_str()) {
                path_bytes = path_bytes
                    .checked_add(entry.path.len())
                    .ok_or(Error::SizeLimit)?;
                if paths.len() >= limits.max_union_paths || path_bytes > limits.max_path_bytes {
                    return Err(Error::SizeLimit);
                }
            }
            paths.entry(&entry.path).or_default()[side] = Some(entry);
        }
    }
    let mut selected = BTreeMap::new();
    let mut conflicts: BTreeMap<&str, Conflict> = BTreeMap::new();
    for (&path, sides) in &paths {
        checkpoint(stop, "path")?;
        match resolve(*sides, stop)? {
            Ok(Some(choice)) => {
                selected.insert(path, choice);
            }
            Ok(None) => {}
            Err(reasons) => {
                conflicts.insert(
                    path,
                    Conflict {
                        reasons,
                        collision_root: None,
                    },
                );
            }
        }
    }
    // Implicit directories are derived from the resolved files only. Each
    // participating ancestor and descendant gets its own conflict, in order.
    for &path in selected.keys() {
        let mut parent = path;
        while let Some((ancestor, _)) = parent.rsplit_once('/') {
            checkpoint(stop, "collision")?;
            if selected.contains_key(ancestor) {
                for involved in [ancestor, path] {
                    let conflict = conflicts.entry(involved).or_default();
                    conflict
                        .reasons
                        .insert(SnapshotMergeConflictKind::DirectoryFile);
                    if conflict
                        .collision_root
                        .as_deref()
                        .is_none_or(|old| ancestor.len() < old.len())
                    {
                        conflict.collision_root = Some(ancestor.into());
                    }
                }
            }
            parent = ancestor;
        }
    }
    let conflicts = conflicts
        .into_iter()
        .map(|(path, c)| {
            checkpoint(stop, "conflict")?;
            Ok(SnapshotMergeConflict {
                path: path.into(),
                reasons: c.reasons.into_iter().collect(),
                collision_root: c.collision_root,
                baseline: inputs[0].files.get(path).cloned(),
                left: inputs[1].files.get(path).cloned(),
                right: inputs[2].files.get(path).cloned(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let candidate = if conflicts.is_empty() {
        Some(build_candidate(&selected, limits, stop)?)
    } else {
        None
    };
    let [baseline, left, right] = inputs;
    let record = SnapshotMergeRecord {
        version: 1,
        baseline: baseline.record,
        left: left.record,
        right: right.record,
        limits,
        candidate: candidate.as_ref().map(|c| c.record.clone()),
        conflicts,
        execution_available: false,
    };
    checkpoint(stop, "seal")?;
    let digest = metadata_hash(
        &("snapshotMergeV1", &record),
        limits.max_metadata_bytes,
        stop,
    )?;
    checkpoint(stop, "sealed")?;
    Ok(SnapshotMerge {
        record,
        digest,
        candidate,
    })
}

fn equal(a: &Entry, b: &Entry, stop: &VolumeCancellation) -> Result<bool> {
    Ok(a.executable == b.executable && equal_bytes(&a.data, &b.data, stop)?)
}
fn equal_bytes(a: &[u8], b: &[u8], stop: &VolumeCancellation) -> Result<bool> {
    if a.len() != b.len() {
        return Ok(false);
    }
    for (a, b) in a.chunks(CHUNK).zip(b.chunks(CHUNK)) {
        checkpoint(stop, "compare")?;
        if a != b {
            return Ok(false);
        }
    }
    Ok(true)
}
type Resolution<'a> =
    std::result::Result<Option<Selection<'a>>, BTreeSet<SnapshotMergeConflictKind>>;
fn resolve<'a>(sides: [Option<&'a Entry>; 3], stop: &VolumeCancellation) -> Result<Resolution<'a>> {
    let [base, left, right] = sides;
    let select = |entry: &'a Entry| {
        Ok(Some(Selection {
            entry,
            executable: entry.executable,
        }))
    };
    match (base, left, right) {
        (_, None, None) => Ok(Ok(None)),
        (None, Some(entry), None) | (None, None, Some(entry)) => Ok(select(entry)),
        (Some(base), Some(entry), None) | (Some(base), None, Some(entry)) => {
            if equal(base, entry, stop)? {
                Ok(Ok(None))
            } else {
                Ok(Err(BTreeSet::from([
                    SnapshotMergeConflictKind::DeleteModify,
                ])))
            }
        }
        (base, Some(left), Some(right)) => {
            let mut reasons = BTreeSet::new();
            let content = if equal_bytes(&left.data, &right.data, stop)? {
                left
            } else if let Some(base) = base {
                if equal_bytes(&left.data, &base.data, stop)? {
                    right
                } else if equal_bytes(&right.data, &base.data, stop)? {
                    left
                } else {
                    reasons.insert(SnapshotMergeConflictKind::Content);
                    left
                }
            } else {
                reasons.insert(SnapshotMergeConflictKind::Content);
                left
            };
            let executable = if left.executable == right.executable {
                left.executable
            } else if let Some(base) = base {
                if left.executable == base.executable {
                    right.executable
                } else {
                    left.executable
                }
            } else {
                reasons.insert(SnapshotMergeConflictKind::ExecutableMode);
                left.executable
            };
            if reasons.is_empty() {
                Ok(Ok(Some(Selection {
                    entry: content,
                    executable,
                })))
            } else {
                Ok(Err(reasons))
            }
        }
    }
}

fn build_candidate(
    selected: &BTreeMap<&str, Selection<'_>>,
    limits: SnapshotMergeLimits,
    stop: &VolumeCancellation,
) -> Result<MergedSnapshotTree> {
    if selected.len() > limits.snapshot.max_files {
        return Err(Error::SizeLimit);
    }
    let mut raw_bytes = 0u64;
    for choice in selected.values() {
        checkpoint(stop, "candidate-size")?;
        raw_bytes = raw_bytes
            .checked_add(choice.entry.data.len() as u64)
            .ok_or(Error::SizeLimit)?;
        if raw_bytes > limits.snapshot.max_total_bytes {
            return Err(Error::SizeLimit);
        }
    }
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(selected.len())
        .map_err(|_| Error::SizeLimit)?;
    let mut files = BTreeMap::new();
    for (&path, choice) in selected {
        checkpoint(stop, "copy-start")?;
        let mut data = Vec::new();
        data.try_reserve_exact(choice.entry.data.len())
            .map_err(|_| Error::SizeLimit)?;
        for chunk in choice.entry.data.chunks(CHUNK) {
            checkpoint(stop, "copy")?;
            data.extend_from_slice(chunk);
        }
        checkpoint(stop, "file-hash")?;
        let fingerprint = FileFingerprint::new(&data, choice.executable)?;
        checkpoint(stop, "file-hashed")?;
        files.insert(path, fingerprint);
        entries.push(Entry {
            path: path.into(),
            executable: choice.executable,
            data,
        });
    }
    let record = MergedSnapshotTreeRecord {
        content_digest: content_id_with_cancellation(&None, &entries, Some(stop))?,
        working_tree_digest: metadata_hash(&files, limits.max_metadata_bytes, stop)?,
        file_count: entries.len(),
        raw_bytes,
    };
    Ok(MergedSnapshotTree { record, entries })
}

fn inspect<'a>(
    snapshot: &'a Snapshot,
    limits: SnapshotMergeLimits,
    stop: &VolumeCancellation,
) -> Result<Input<'a>> {
    checkpoint(stop, "input")?;
    // Cap metadata before the archive encoder clones it. Its existing metadata
    // validator then enforces the exact archive-compatible path/id semantics.
    validate_limits(snapshot.limits)?;
    if snapshot.entries.len() > limits.snapshot.max_files
        || snapshot.selected_paths.len() > snapshot.limits.max_files
        || snapshot.observed.len() > snapshot.limits.max_files.saturating_mul(2)
        || snapshot.source_root.as_os_str().len() > 4096
        || snapshot.id.len() > 64
        || snapshot
            .source_head
            .as_ref()
            .is_some_and(|id| id.len() > 40)
    {
        return Err(Error::SizeLimit);
    }
    let mut metadata_bytes = 0usize;
    for path in snapshot
        .entries
        .iter()
        .map(|e| &e.path)
        .chain(snapshot.selected_paths.iter())
        .chain(snapshot.observed.keys())
    {
        checkpoint(stop, "input-path")?;
        metadata_bytes = metadata_bytes
            .checked_add(path.len())
            .ok_or(Error::SizeLimit)?;
        // Reject before path validation can include the original spelling in
        // an UnsafePath error and copy an oversized caller-owned string.
        if path.len() > 4096 || metadata_bytes > limits.max_path_bytes {
            return Err(Error::SizeLimit);
        }
        safe_fs::relative(Path::new(path))?;
    }
    for value in snapshot.observed.values().flatten() {
        checkpoint(stop, "input-observation")?;
        if value.len() != 64 {
            return Err(Error::Integrity);
        }
    }
    let mut raw_bytes = 0u64;
    for entry in &snapshot.entries {
        checkpoint(stop, "input-size")?;
        raw_bytes = raw_bytes
            .checked_add(entry.data.len() as u64)
            .ok_or(Error::SizeLimit)?;
        if entry.data.len() as u64 > limits.snapshot.max_file_bytes
            || raw_bytes > limits.snapshot.max_total_bytes
        {
            return Err(Error::SizeLimit);
        }
    }
    // Pure sink/stream hashing; never opens a source path or writes a native file.
    snapshot.write_archive_with_cancellation(&mut std::io::sink(), stop)?;
    let mut files = BTreeMap::new();
    for entry in &snapshot.entries {
        checkpoint(stop, "input-hash")?;
        let file = FileFingerprint::new(&entry.data, entry.executable)?;
        checkpoint(stop, "input-hashed")?;
        files.insert(entry.path.as_str(), file);
    }
    let record = SnapshotMergeInput {
        snapshot_id: snapshot.id.clone(),
        capture_digest: snapshot.capture_digest_with_cancellation(stop)?,
        working_tree_digest: metadata_hash(&files, limits.max_metadata_bytes, stop)?,
        file_count: files.len(),
        raw_bytes,
    };
    Ok(Input {
        snapshot,
        files,
        record,
    })
}

fn metadata_hash(
    value: &impl Serialize,
    limit: usize,
    stop: &VolumeCancellation,
) -> Result<String> {
    struct Writer<'a> {
        hash: Sha256,
        bytes: usize,
        limit: usize,
        exceeded: bool,
        stop: &'a VolumeCancellation,
    }
    impl Write for Writer<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.stop.is_cancelled() {
                return Err(std::io::Error::other("snapshot merge cancelled"));
            }
            self.bytes = self.bytes.saturating_add(bytes.len());
            if self.bytes > self.limit {
                self.exceeded = true;
                return Err(std::io::Error::other("snapshot merge metadata limit"));
            }
            self.hash.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    checkpoint(stop, "metadata")?;
    let mut writer = Writer {
        hash: Sha256::new(),
        bytes: 0,
        limit,
        exceeded: false,
        stop,
    };
    let result = serde_json::to_writer(&mut writer, value);
    check_cancellation(Some(stop))?;
    if writer.exceeded {
        return Err(Error::SizeLimit);
    }
    result?;
    Ok(hex::encode(writer.hash.finalize()))
}
fn checkpoint(stop: &VolumeCancellation, _point: &str) -> Result<()> {
    check_cancellation(Some(stop))?;
    #[cfg(test)]
    tests::checkpoint(stop, _point);
    check_cancellation(Some(stop))
}

#[cfg(test)]
#[path = "snapshot_merge_tests.rs"]
mod tests;
