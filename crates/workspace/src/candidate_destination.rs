//! Bounded original-checkout observations for exact candidate preview.
//! These data neither authorize writes nor establish atomicity or quiescence.
use super::*;
use crate::{VolumeCancellation, VolumeOperationOptions};
use std::{
    ffi::CString,
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    sync::mpsc,
    time::{Duration, Instant},
};
#[path = "candidate_destination_git.rs"]
mod git;

const PATH_BYTES: usize = 16 * 1024 * 1024;
const INDEX_BYTES: usize = 16 * 1024 * 1024;
const MAX_PATHS: usize = 50_000;
const MAX_NODES: usize = 150_000;
const FILE_BYTES: u64 = 32 * 1024 * 1024;
const TOTAL_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateDestinationLimits {
    pub page_size: usize,
    pub max_paths: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_index_bytes: usize,
    pub max_path_bytes: usize,
}
impl Default for CandidateDestinationLimits {
    fn default() -> Self {
        Self {
            page_size: 64,
            max_paths: MAX_PATHS,
            max_file_bytes: FILE_BYTES,
            max_total_bytes: TOTAL_BYTES,
            max_index_bytes: INDEX_BYTES,
            max_path_bytes: PATH_BYTES,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CandidateDestinationChange {
    Added,
    Modified,
    Deleted,
    ModeOnly,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CandidateDestinationKind {
    Absent,
    Regular,
    Directory,
    Unsupported,
    Blocked,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CandidateDestinationIssue {
    WorkingDiffersFromBaseline,
    ChangedSinceCapture,
    UnselectedDirtyAtCapture,
    PathCollision,
    AncestorObstruction,
    IndexConflict,
    IndexDiffersFromBaseline,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateDestinationIndexEntry {
    pub stage: u8,
    pub git_object_id: String,
    pub executable: bool,
    pub assume_valid: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateDestinationEntry {
    pub path: String,
    pub change: CandidateDestinationChange,
    pub baseline: Option<FileFingerprint>,
    pub candidate: Option<FileFingerprint>,
    pub destination_kind: CandidateDestinationKind,
    pub destination: Option<FileFingerprint>,
    pub obstruction_path: Option<String>,
    pub captured_working_observed: bool,
    pub captured_working_fingerprint: Option<String>,
    pub changed_since_capture: Option<bool>,
    pub index: Vec<CandidateDestinationIndexEntry>,
    pub issues: Vec<CandidateDestinationIssue>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateDestinationRecord {
    pub source_head: Option<String>,
    pub observed_head: Option<String>,
    pub head_changed: bool,
    pub index_hash: Option<String>,
    pub index_entry_count: usize,
    pub index_conflict_path_count: usize,
    pub index_compared_to_capture: bool,
    pub entries: Vec<CandidateDestinationEntry>,
    pub limits: CandidateDestinationLimits,
}
/// Immutable sampled metadata. It retains no write, approval or native owner.
pub struct CandidateDestinationObservation {
    record: CandidateDestinationRecord,
    digest: String,
}
impl CandidateDestinationObservation {
    pub fn record(&self) -> &CandidateDestinationRecord {
        &self.record
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
}
struct Control {
    stop: VolumeCancellation,
    deadline: Instant,
    _wake: DeadlineWake,
}
struct DeadlineWake(Option<mpsc::SyncSender<()>>);
impl Drop for DeadlineWake {
    fn drop(&mut self) {
        self.0.take();
    }
}
impl Control {
    fn new(options: &VolumeOperationOptions) -> Result<Self> {
        if options.timeout.is_zero() {
            return Err(Error::SizeLimit);
        }
        let duration = options.timeout.min(Duration::from_secs(30));
        let stop = options.cancellation.clone();
        let deadline = Instant::now()
            .checked_add(duration)
            .ok_or(Error::SizeLimit)?;
        let (send, recv) = mpsc::sync_channel(0);
        let wake_stop = stop.clone();
        std::thread::Builder::new()
            .name("candidate-preview-deadline".into())
            .spawn(move || {
                if matches!(
                    recv.recv_timeout(duration),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    wake_stop.cancel();
                }
            })?;
        let control = Self {
            stop,
            deadline,
            _wake: DeadlineWake(Some(send)),
        };
        control.check("begin")?;
        Ok(control)
    }
    fn check(&self, point: &'static str) -> Result<()> {
        #[cfg(test)]
        tests::checkpoint(&self.stop, point);
        #[cfg(not(test))]
        let _ = point;
        if Instant::now() >= self.deadline {
            self.stop.cancel();
        }
        check_cancellation(Some(&self.stop))
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Stamp(u64, u64, u64, i64, i64, i64, i64, u32, u64);
fn stamp(m: &fs::Metadata) -> Stamp {
    Stamp(
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
        m.mode(),
        m.nlink(),
    )
}
#[derive(Default, PartialEq, Eq, Serialize)]
struct Trace {
    nodes: BTreeMap<String, Stamp>,
    path_bytes: usize,
}
impl Trace {
    fn add(&mut self, path: &str, m: &fs::Metadata) -> Result<()> {
        self.add_stamp(path, stamp(m))
    }
    fn add_stamp(&mut self, path: &str, value: Stamp) -> Result<()> {
        if let Some(old) = self.nodes.get(path) {
            if old != &value {
                return Err(Error::SourceChanged);
            }
        } else {
            self.path_bytes = self
                .path_bytes
                .checked_add(path.len())
                .ok_or(Error::SizeLimit)?;
            if self.nodes.len() >= MAX_NODES || self.path_bytes > PATH_BYTES {
                return Err(Error::SizeLimit);
            }
            self.nodes.insert(path.into(), value);
        }
        Ok(())
    }
}
struct PathRead {
    kind: CandidateDestinationKind,
    fingerprint: Option<FileFingerprint>,
    capture_hash: Option<String>,
    obstruction: Option<String>,
    bytes: Vec<u8>,
}
impl PathRead {
    fn kind(kind: CandidateDestinationKind, obstruction: Option<String>) -> Self {
        Self {
            kind,
            fingerprint: None,
            capture_hash: None,
            obstruction,
            bytes: vec![],
        }
    }
}
fn stat_at(parent: &File, name: &CString) -> Result<Option<libc::stat>> {
    let mut out = std::mem::MaybeUninit::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            out.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        let e = std::io::Error::last_os_error();
        return if e.kind() == std::io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(e.into())
        };
    }
    Ok(Some(unsafe { out.assume_init() }))
}
fn stat_stamp(s: &libc::stat) -> Stamp {
    Stamp(
        s.st_dev as u64,
        s.st_ino,
        s.st_size as u64,
        s.st_mtime,
        s.st_mtime_nsec,
        s.st_ctime,
        s.st_ctime_nsec,
        s.st_mode as u32,
        s.st_nlink as u64,
    )
}
fn same_stat(s: &libc::stat, m: &fs::Metadata) -> bool {
    stat_stamp(s) == stamp(m)
}
fn open_at(parent: &File, name: &CString, flags: i32) -> Result<File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn read_path(
    root: &Root,
    path: &str,
    limit: u64,
    retain: bool,
    control: &Control,
    trace: &mut Trace,
) -> Result<PathRead> {
    control.check("path")?;
    root.verify()?;
    let mut parent = root.directory.try_clone()?;
    trace.add("", &parent.metadata()?)?;
    let parts: Vec<_> = path.split('/').collect();
    let mut prefix = String::new();
    for (i, component) in parts.iter().enumerate() {
        control.check("component")?;
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(component);
        let name = CString::new(*component).map_err(|_| Error::Integrity)?;
        let before_parent = stamp(&parent.metadata()?);
        let Some(s) = stat_at(&parent, &name)? else {
            return Ok(PathRead::kind(CandidateDestinationKind::Absent, None));
        };
        trace.add_stamp(&prefix, stat_stamp(&s))?;
        let mode = s.st_mode as u32 & libc::S_IFMT as u32;
        let leaf = i + 1 == parts.len();
        if !leaf && mode != libc::S_IFDIR as u32 {
            return Ok(PathRead::kind(
                CandidateDestinationKind::Blocked,
                Some(prefix),
            ));
        }
        if leaf && mode != libc::S_IFREG as u32 {
            return Ok(PathRead::kind(
                if mode == libc::S_IFDIR as u32 {
                    CandidateDestinationKind::Directory
                } else {
                    CandidateDestinationKind::Unsupported
                },
                Some(prefix),
            ));
        }
        let mut file = open_at(&parent, &name, if leaf { 0 } else { libc::O_DIRECTORY })?;
        let before = file.metadata()?;
        if !same_stat(&s, &before) {
            return Err(Error::SourceChanged);
        }
        trace.add(&prefix, &before)?;
        if leaf {
            if before.len() > limit {
                return Err(Error::SizeLimit);
            }
            let executable = before.mode() & 0o111 != 0;
            let mut hash = Sha256::new();
            let mut captured = Sha256::new();
            captured.update(if executable {
                b"executable\0".as_slice()
            } else {
                b"regular\0".as_slice()
            });
            let mut oid = sha1::Sha1::new();
            oid.update(format!("blob {}\0", before.len()).as_bytes());
            let mut total = 0u64;
            let mut retained = vec![];
            let mut chunk = [0; 64 * 1024];
            loop {
                control.check("read")?;
                let n = file.read(&mut chunk)?;
                if n == 0 {
                    break;
                }
                total = total
                    .checked_add(n as u64)
                    .filter(|n| *n <= limit && *n <= before.len())
                    .ok_or(Error::SizeLimit)?;
                hash.update(&chunk[..n]);
                captured.update(&chunk[..n]);
                oid.update(&chunk[..n]);
                if retain {
                    retained.extend_from_slice(&chunk[..n]);
                }
            }
            if total != before.len()
                || stamp(&before) != stamp(&file.metadata()?)
                || stat_at(&parent, &name)?.is_none_or(|s| !same_stat(&s, &before))
                || before_parent != stamp(&parent.metadata()?)
            {
                return Err(Error::SourceChanged);
            }
            root.verify()?;
            control.check("readEnd")?;
            return Ok(PathRead {
                kind: CandidateDestinationKind::Regular,
                fingerprint: Some(FileFingerprint {
                    git_object_id: hex::encode(oid.finalize()),
                    content_hash: hex::encode(hash.finalize()),
                    bytes: total,
                    executable,
                }),
                capture_hash: Some(hex::encode(captured.finalize())),
                obstruction: None,
                bytes: retained,
            });
        }
        if stat_at(&parent, &name)?.is_none_or(|s| !same_stat(&s, &before))
            || before_parent != stamp(&parent.metadata()?)
        {
            return Err(Error::SourceChanged);
        }
        parent = file;
    }
    Err(Error::Integrity)
}
fn metadata(
    root: &Root,
    path: &str,
    cap: u64,
    control: &Control,
    trace: &mut Trace,
) -> Result<Option<Vec<u8>>> {
    let r = read_path(root, path, cap, true, control, trace)?;
    match r.kind {
        CandidateDestinationKind::Absent => Ok(None),
        CandidateDestinationKind::Regular => Ok(Some(r.bytes)),
        _ => Err(Error::Unsupported(
            "Original Git metadata is redirected or not a regular file".into(),
        )),
    }
}
#[derive(PartialEq, Eq, Serialize)]
struct Pass {
    record: CandidateDestinationRecord,
    trace: Trace,
    git: git::GitFacts,
}

// Private application seam. Reuses the exact preview Git parser and its explicit
// source limits, but never invokes the preview's smaller changed-path limits.
// Root mtime/ctime change during our own sibling staging; only Git node stamps
// belong to this binding. Root identity is held and checked independently.
pub(super) fn application_git_binding(
    root: &Root,
    options: &VolumeOperationOptions,
) -> Result<String> {
    let control = Control::new(options)?;
    let mut trace = Trace::default();
    let facts = git::observe(root, &control, &mut trace)?;
    trace.nodes.remove("");
    root.verify()?;
    control.check("application-git-binding")?;
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        "candidateApplicationGitV1",
        facts,
        trace.nodes,
    ))?)))
}

// Bound every caller-owned spelling before validation can copy it into an
// error or archive metadata. This does not authenticate the caller's snapshot.
fn preflight_snapshot(snapshot: &Snapshot, control: &Control) -> Result<()> {
    validate_limits(snapshot.limits)?;
    if snapshot.limits.max_files > MAX_PATHS
        || snapshot.limits.max_file_bytes > FILE_BYTES
        || snapshot.limits.max_total_bytes > TOTAL_BYTES
        || snapshot.entries.len() > snapshot.limits.max_files
        || snapshot.selected_paths.len() > snapshot.limits.max_files
        || snapshot.observed.len() > snapshot.limits.max_files.saturating_mul(2)
        || snapshot.source_root.as_os_str().len() > 4096
        || snapshot.id.len() > 64
        || snapshot.source_head.as_ref().is_some_and(|v| v.len() > 40)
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
        control.check("inputPath")?;
        metadata_bytes = metadata_bytes
            .checked_add(path.len())
            .ok_or(Error::SizeLimit)?;
        if path.len() > 4096 || metadata_bytes > PATH_BYTES {
            return Err(Error::SizeLimit);
        }
        safe_fs::relative(Path::new(path))?;
    }
    for value in snapshot.observed.values().flatten() {
        control.check("inputObservation")?;
        if value.len() != 64 {
            return Err(Error::Integrity);
        }
    }
    let mut raw_bytes = 0u64;
    for entry in &snapshot.entries {
        control.check("inputSize")?;
        raw_bytes = raw_bytes
            .checked_add(entry.data.len() as u64)
            .ok_or(Error::SizeLimit)?;
        if entry.data.len() as u64 > FILE_BYTES || raw_bytes > TOTAL_BYTES {
            return Err(Error::SizeLimit);
        }
    }
    Ok(())
}

/// Observe only an authenticated caller's immutable baseline/candidate at the
/// baseline's original root. The caller must authenticate provenance separately.
/// No user file, Git index/ref, Store record or application intent is written.
pub fn observe_candidate_destination(
    snapshot: &Snapshot,
    merge: &SnapshotMerge,
    options: &VolumeOperationOptions,
) -> Result<CandidateDestinationObservation> {
    let control = Control::new(options)?;
    preflight_snapshot(snapshot, &control)?;
    snapshot.validate_with_cancellation(Some(&control.stop))?;
    let capture = snapshot.capture_digest_with_cancellation(&control.stop)?;
    control.check("validated")?;
    if merge.record().baseline.snapshot_id != snapshot.id
        || merge.record().baseline.capture_digest != capture
    {
        return Err(Error::Integrity);
    }
    let candidate = merge
        .candidate()
        .ok_or_else(|| Error::Unsupported("A clean candidate is required".into()))?;
    let baseline: BTreeMap<_, _> = snapshot
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e))
        .collect();
    let mut paths = BTreeSet::new();
    let mut path_bytes = 0usize;
    for path in snapshot
        .entries
        .iter()
        .map(|e| e.path.as_str())
        .chain(candidate.files().map(|(p, _, _)| p))
    {
        control.check("manifest")?;
        if paths.insert(path) {
            path_bytes = path_bytes.checked_add(path.len()).ok_or(Error::SizeLimit)?;
            if paths.len() > 2 * MAX_PATHS || path_bytes > PATH_BYTES {
                return Err(Error::SizeLimit);
            }
        }
    }
    let merged: BTreeMap<_, _> = candidate.files().map(|(p, b, m)| (p, (b, m))).collect();
    let mut changes = vec![];
    for path in paths {
        control.check("manifest")?;
        let old = baseline
            .get(path)
            .map(|e| FileFingerprint::new(&e.data, e.executable))
            .transpose()?;
        let new = merged
            .get(path)
            .map(|(b, m)| FileFingerprint::new(b, *m))
            .transpose()?;
        if old == new {
            continue;
        }
        if changes.len() >= MAX_PATHS {
            return Err(Error::SizeLimit);
        }
        let change = match (&old, &new) {
            (None, Some(_)) => CandidateDestinationChange::Added,
            (Some(_), None) => CandidateDestinationChange::Deleted,
            (Some(a), Some(b)) if a.content_hash == b.content_hash => {
                CandidateDestinationChange::ModeOnly
            }
            _ => CandidateDestinationChange::Modified,
        };
        changes.push((path.to_owned(), change, old, new));
    }
    // The held original root must match before any repository/file content read.
    let root = Root::open(&snapshot.source_root)?;
    if root.path != snapshot.source_root
        || safe_fs::identity(&root.directory.metadata()?) != snapshot.source_identity
    {
        return Err(Error::SourceChanged);
    }
    let first = pass(&root, snapshot, &changes, &control)?;
    control.check("betweenPasses")?;
    let second = pass(&root, snapshot, &changes, &control)?;
    if first != second {
        return Err(Error::SourceChanged);
    }
    root.verify()?;
    control.check("complete")?;
    struct HashWriter<'a> {
        hash: Sha256,
        bytes: usize,
        control: &'a Control,
    }
    impl Write for HashWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.control
                .check("digest")
                .map_err(|_| std::io::Error::other("destination preview cancelled"))?;
            self.bytes = self
                .bytes
                .checked_add(bytes.len())
                .filter(|n| *n <= 64 * 1024 * 1024)
                .ok_or_else(|| std::io::Error::other("destination metadata limit"))?;
            self.hash.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = HashWriter {
        hash: Sha256::new(),
        bytes: 0,
        control: &control,
    };
    let encoded = serde_json::to_writer(&mut writer, &(1, &capture, merge.digest(), &first));
    control.check("digestEnd")?;
    encoded?;
    let digest = hex::encode(writer.hash.finalize());
    control.check("return")?;
    Ok(CandidateDestinationObservation {
        record: first.record,
        digest,
    })
}
type Change = (
    String,
    CandidateDestinationChange,
    Option<FileFingerprint>,
    Option<FileFingerprint>,
);
fn pass(root: &Root, snapshot: &Snapshot, changes: &[Change], control: &Control) -> Result<Pass> {
    let mut trace = Trace::default();
    let facts = git::observe(root, control, &mut trace)?;
    let mut entries = Vec::with_capacity(changes.len());
    let mut total = 0u64;
    let originals: BTreeMap<_, _> = snapshot
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e))
        .collect();
    for (path, change, baseline, candidate) in changes {
        control.check("entry")?;
        let read = read_path(
            root,
            path,
            FILE_BYTES.min(TOTAL_BYTES - total),
            false,
            control,
            &mut trace,
        )?;
        total = total
            .checked_add(read.fingerprint.as_ref().map_or(0, |f| f.bytes))
            .filter(|n| *n <= TOTAL_BYTES)
            .ok_or(Error::SizeLimit)?;
        let captured = snapshot.observed.get(path);
        let changed = captured.map(|old| {
            read.kind != CandidateDestinationKind::Absent
                && read.kind != CandidateDestinationKind::Regular
                || *old != read.capture_hash
        });
        let index = facts.index.get(path).cloned().unwrap_or_default();
        let mut issues = vec![];
        if baseline != &read.fingerprint
            || !matches!(
                read.kind,
                CandidateDestinationKind::Absent | CandidateDestinationKind::Regular
            )
        {
            issues.push(CandidateDestinationIssue::WorkingDiffersFromBaseline);
        }
        if changed == Some(true) {
            issues.push(CandidateDestinationIssue::ChangedSinceCapture);
        }
        let original = originals.get(path.as_str()).map(|e| entry_fingerprint(e));
        if captured.is_some_and(|v| v != &original)
            && snapshot.selected_paths.binary_search(path).is_err()
        {
            issues.push(CandidateDestinationIssue::UnselectedDirtyAtCapture);
        }
        if matches!(
            read.kind,
            CandidateDestinationKind::Directory | CandidateDestinationKind::Unsupported
        ) || baseline.is_none() && read.kind == CandidateDestinationKind::Regular
        {
            issues.push(CandidateDestinationIssue::PathCollision);
        }
        if read.kind == CandidateDestinationKind::Blocked {
            issues.push(CandidateDestinationIssue::AncestorObstruction);
        }
        if index.iter().any(|i| i.stage != 0) {
            issues.push(CandidateDestinationIssue::IndexConflict);
        }
        let index_matches = match (baseline, &index[..]) {
            (None, []) => true,
            (Some(b), [i]) => {
                i.stage == 0 && i.git_object_id == b.git_object_id && i.executable == b.executable
            }
            _ => false,
        };
        if !index_matches {
            issues.push(CandidateDestinationIssue::IndexDiffersFromBaseline);
        }
        entries.push(CandidateDestinationEntry {
            path: path.clone(),
            change: *change,
            baseline: baseline.clone(),
            candidate: candidate.clone(),
            destination_kind: read.kind,
            destination: read.fingerprint,
            obstruction_path: read.obstruction,
            captured_working_observed: captured.is_some(),
            captured_working_fingerprint: captured.cloned().flatten(),
            changed_since_capture: changed,
            index,
            issues,
        });
    }
    let index_entry_count = facts.index.values().map(Vec::len).sum();
    let index_conflict_path_count = facts
        .index
        .values()
        .filter(|v| v.iter().any(|e| e.stage != 0))
        .count();
    root.verify()?;
    control.check("passEnd")?;
    Ok(Pass {
        record: CandidateDestinationRecord {
            source_head: snapshot.source_head.clone(),
            observed_head: facts.head.clone(),
            head_changed: snapshot.source_head != facts.head,
            index_hash: facts.index_hash.clone(),
            index_entry_count,
            index_conflict_path_count,
            index_compared_to_capture: false,
            entries,
            limits: CandidateDestinationLimits::default(),
        },
        trace,
        git: facts,
    })
}
#[cfg(test)]
#[path = "candidate_destination_tests.rs"]
mod tests;
